//! Lets other computers in, and connects them with the screen and the input of this one.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use data_encoding::HEXLOWER;
use tokio::sync::mpsc as queue;
use tokio::sync::{Notify, Semaphore, watch};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use uuid::Uuid;
use zestrel_net::{
    Connection, Incoming, Input, Network, Numbers, RecvStream, SendStream, ToHost, ToViewer, close, read_message,
    send_sound, write_message,
};
use zestrel_protocol::{Control, Visitor};

use crate::gate::{Gate, Rules, closed, lets_through};
use crate::guests::{Admitted, Entry, Guest, Guests};

/// The announcement comes through the server, and may be slower than the computer itself.
const ANNOUNCEMENT_LIMIT: Duration = Duration::from_secs(5);
const GREETING_LIMIT: Duration = Duration::from_secs(10);
/// Strangers can knock too. More at once are turned away.
const MOST_WAITING: usize = 16;
/// Input that waits for this computer. The viewer has to wait too when it's full.
const MOST_INPUT: usize = 256;
/// Programs repeat a held key after 250 ms at the earliest. Until then a silent viewer has to be noticed.
const SILENCE: Duration = Duration::from_millis(200);
const MOST_WISHES: usize = 64;
/// How often somebody at this computer is looked for.
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// Viewers ask twice a second. More often is nonsense.
const PONG_PAUSE: Duration = Duration::from_millis(100);
const SOUND_PAUSE: Duration = Duration::from_secs(5);

/// Gets every packet with sound.
pub type Ears = Box<dyn FnMut(&[u8]) + Send>;

/// The screen and the input of a computer.
pub trait Desk: Send + Sync + 'static {
    /// Sends the screen until the session is over. Runs on a thread of its own.
    fn show(&self, stage: Stage) -> Result<()>;

    /// Does what the viewer did. Runs on another thread, always the same one during a session. Ends with
    /// [`Input::ReleaseAll`].
    fn act(&self, input: Input);

    /// Nothing came from the viewer for a moment, and nobody knows whether keys are still held. On the thread of `act`.
    fn miss_viewer(&self) {}

    /// The viewer may no longer use this. Lets go of what it holds there. On the thread of `act`.
    fn take_away(&self, _: Control) {
        self.act(Input::ReleaseAll);
    }

    /// When somebody last moved the mouse of this computer itself.
    fn last_used(&self) -> Option<Instant> {
        None
    }

    /// Whether [`Desk::listen`] works.
    fn has_sound(&self) -> bool {
        false
    }

    /// Passes on packets with the sound of this computer, until the result is dropped.
    fn listen(&self, _: Ears) -> Result<Box<dyn Send>> {
        anyhow::bail!("this computer has no sound")
    }

    /// Whether [`Input::MoveBy`] works.
    fn takes_relative_mouse(&self) -> bool {
        false
    }
}

/// What the viewer wants from the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    Screen(String),
    Keyframe,
    Attention,
}

/// The way from a screen to its viewer.
pub struct Stage {
    pub connection: Connection,
    messages: queue::UnboundedSender<ToViewer>,
    wishes: mpsc::Receiver<Wish>,
    numbers: Arc<Mutex<Numbers>>,
}

impl Stage {
    /// How it goes, for viewers who want to know.
    pub fn report(&self, numbers: Numbers) {
        *lock(&self.numbers) = numbers;
    }

    pub fn is_over(&self) -> bool {
        self.connection.close_reason().is_some()
    }

    /// These arrive for sure, and in order.
    pub fn tell(&self, message: ToViewer) {
        // Nobody listens any more once the session is over.
        let _ = self.messages.send(message);
    }

    /// Wishes since the last call.
    pub fn wishes(&self) -> impl Iterator<Item = Wish> {
        self.wishes.try_iter()
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Shared {
    rules: watch::Receiver<Rules>,
    guests: Mutex<Guests>,
    announced: Notify,
    list: watch::Sender<Vec<Guest>>,
    /// Held by a session until it let go of the screen and every key.
    desk: tokio::sync::Mutex<()>,
}

impl Shared {
    fn guests(&self) -> MutexGuard<'_, Guests> {
        lock(&self.guests)
    }

    fn update_list(&self) {
        let new = self.guests().list();
        self.list.send_if_modified(|old| {
            let is_news = *old != new;
            *old = new;
            is_news
        });
    }
}

/// Accepts sessions until it is dropped.
pub struct Host {
    shared: Arc<Shared>,
    door: JoinHandle<()>,
}

impl Host {
    /// Needs a Tokio runtime.
    pub fn start(network: Network, desk: Arc<dyn Desk>, rules: watch::Receiver<Rules>) -> Self {
        let shared = Arc::new(Shared {
            rules,
            guests: Mutex::default(),
            announced: Notify::new(),
            list: watch::Sender::default(),
            desk: tokio::sync::Mutex::default(),
        });
        let waiting = Arc::new(Semaphore::new(MOST_WAITING));
        let inside = shared.clone();
        let door = tokio::spawn(async move {
            while let Some(incoming) = network.incoming().await {
                let Ok(place) = waiting.clone().try_acquire_owned() else {
                    incoming.refuse();
                    continue;
                };
                let (shared, desk) = (inside.clone(), desk.clone());
                tokio::spawn(async move {
                    let admitted = admit(&shared, incoming).await;
                    drop(place);
                    match admitted {
                        Ok(Some((guest, limit, connection))) => {
                            receive(&shared, desk, (guest, limit), connection).await
                        }
                        Ok(None) => {}
                        Err(error) => tracing::debug!("a computer didn't get in: {error:#}"),
                    }
                });
            }
        });
        Self { shared, door }
    }

    /// Lets this computer in within the next minute.
    pub fn expect(&self, visitor: Visitor) {
        self.shared.guests().expect(visitor, Instant::now());
        self.shared.announced.notify_waiters();
    }

    /// Changes what this computer may use here, at once.
    pub fn limit(&self, device: Uuid, control: Control) {
        self.shared.guests().limit(device, control);
        self.shared.update_list();
    }

    /// This computer may no longer be here.
    pub fn dismiss(&self, device: Uuid) {
        let connection = self.shared.guests().dismiss(device);
        end(connection);
    }

    pub fn dismiss_everyone(&self) {
        let connection = self.shared.guests().dismiss_everyone();
        end(connection);
    }

    pub fn guests(&self) -> watch::Receiver<Vec<Guest>> {
        self.shared.list.subscribe()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.door.abort();
        self.dismiss_everyone();
    }
}

fn end(connection: Option<Connection>) {
    if let Some(connection) = connection {
        connection.close(close::ENDED_BY_HOST.into(), b"");
    }
}

type Limit = watch::Receiver<Control>;

async fn admit(shared: &Shared, incoming: Incoming) -> Result<Option<(Guest, Limit, Connection)>> {
    let connection = timeout(GREETING_LIMIT, incoming).await.context("too slow")??;
    // Whoever connected has proven to hold this key.
    let key = HEXLOWER.encode(connection.remote_id().as_bytes());
    let expected = async {
        loop {
            let announced = shared.announced.notified();
            tokio::pin!(announced);
            // From here on no announcement is missed.
            announced.as_mut().enable();
            if let Some(admitted) = shared.guests().enter(&key, &connection, Instant::now()) {
                return admitted;
            }
            announced.await;
        }
    };
    let Ok(Admitted { guest, limit, entry }) = timeout(ANNOUNCEMENT_LIMIT, expected).await else {
        connection.close(close::NOT_EXPECTED.into(), b"");
        return Ok(None);
    };
    match entry {
        Entry::Start => {}
        Entry::Replace(earlier) => earlier.close(close::DONE.into(), b""),
        Entry::Busy => {
            connection.close(close::BUSY.into(), b"");
            return Ok(None);
        }
    }
    Ok(Some((guest, limit, connection)))
}

async fn receive(shared: &Shared, desk: Arc<dyn Desk>, (guest, limit): (Guest, Limit), connection: Connection) {
    tracing::info!("{} is connected", guest.name);
    shared.update_list();
    {
        let _desk = shared.desk.lock().await;
        if let Err(error) = run(desk, Gate::new(limit.clone(), shared.rules.clone()), limit, &connection).await {
            tracing::debug!("the session ended: {error:#}");
        }
    }
    // Without an effect if it's closed already.
    connection.close(close::DONE.into(), b"");
    shared.guests().leave(&connection);
    shared.update_list();
    tracing::info!("{} is gone", guest.name);
}

/// What the input thread has to deal with.
enum Action {
    Do(Input),
    /// Nothing came from the viewer for a moment.
    Silence,
    /// What it may do is perhaps not the same any more.
    Look,
}

async fn run(desk: Arc<dyn Desk>, gate: Gate, limit: Limit, connection: &Connection) -> Result<()> {
    // The viewer opens both, and says something on each at once.
    let streams = async {
        let (sender, receiver) = connection.accept_bi().await?;
        let input = connection.accept_uni().await?;
        anyhow::Ok((sender, receiver, input))
    };
    let (sender, receiver, input) = timeout(GREETING_LIMIT, streams).await.context("too slow")??;
    let (messages, to_send) = queue::unbounded_channel();
    let (wishing, wishes) = mpsc::sync_channel(MOST_WISHES);
    let gate = Arc::new(Mutex::new(gate));
    let numbers = Arc::<Mutex<Numbers>>::default();
    let _ = messages.send(ToViewer::Offers {
        relative_mouse: desk.takes_relative_mouse(),
        sound: desk.has_sound(),
    });
    let wants_sound = watch::Sender::new(false);
    let answers = messages.clone();
    let stage = Stage {
        connection: connection.clone(),
        messages,
        wishes,
        numbers: numbers.clone(),
    };
    let screen = desk.clone();
    let on_failure = connection.clone();
    let screen = thread::Builder::new().name("screen".to_owned()).spawn(move || {
        if let Err(error) = screen.show(stage)
            && on_failure.close_reason().is_none()
        {
            tracing::error!("the screen can't be shown: {error:#}");
            on_failure.close(close::FAILED.into(), b"");
        }
    })?;
    let (acting, mut actions) = queue::channel(MOST_INPUT);
    let (watched, open) = (desk.clone(), gate.clone());
    let hands = thread::Builder::new().name("input".to_owned()).spawn(move || {
        let mut before = Control::ALL;
        while let Some(action) = actions.blocking_recv() {
            let now = lock(&open).open(desk.last_used(), Instant::now());
            let taken = closed(before, now);
            if taken != Control::NOTHING {
                desk.take_away(taken);
            }
            before = now;
            match action {
                Action::Do(input) if lets_through(now, &input) => desk.act(input),
                Action::Silence => desk.miss_viewer(),
                Action::Do(_) | Action::Look => {}
            }
        }
        desk.act(Input::ReleaseAll);
    })?;
    // A session is over as soon as one of these is.
    let result = tokio::select! {
        result = send(sender, to_send) => result,
        result = read_wishes(receiver, wishing, &gate, (&answers, &numbers), &wants_sound) => result,
        result = read_input(input, acting.clone()) => result,
        result = keep_looking(&*watched, &gate, limit, &answers, acting) => result,
        () = share_sound(&*watched, &gate, wants_sound.subscribe(), connection) => Ok(()),
        reason = connection.closed() => Err(reason.into()),
    };
    connection.close(close::DONE.into(), b"");
    // The next session must not begin while this one still holds a key.
    let threads = tokio::task::spawn_blocking(move || {
        let _ = hands.join();
        let _ = screen.join();
    });
    let _ = threads.await;
    result
}

async fn send(mut stream: SendStream, mut messages: queue::UnboundedReceiver<ToViewer>) -> Result<()> {
    while let Some(message) = messages.recv().await {
        write_message(&mut stream, &message).await?;
    }
    // The screen says itself why it ended.
    std::future::pending().await
}

/// Tells the viewer what it may do, after each change. The input thread checks that itself, but needs a push to let go.
async fn keep_looking(
    desk: &dyn Desk,
    gate: &Mutex<Gate>,
    mut limit: Limit,
    answers: &queue::UnboundedSender<ToViewer>,
    actions: queue::Sender<Action>,
) -> Result<()> {
    let (mut allowed, mut left_over) = (Control::ALL, Control::ALL);
    let mut before = Control::ALL;
    loop {
        let (new_allowed, new_left_over, open) = {
            let (gate, used, now) = (lock(gate), desk.last_used(), Instant::now());
            (gate.limit(), gate.left_over(used, now), gate.open(used, now))
        };
        if std::mem::replace(&mut allowed, new_allowed) != new_allowed {
            answers.send(ToViewer::Allowed { control: new_allowed })?;
        }
        if std::mem::replace(&mut left_over, new_left_over) != new_left_over {
            answers.send(ToViewer::Paused { control: new_left_over })?;
        }
        if std::mem::replace(&mut before, open) != open {
            actions.send(Action::Look).await?;
        }
        // The guest is removed from the list only after this.
        tokio::select! {
            changed = limit.changed() => changed?,
            () = tokio::time::sleep(LOOK_EVERY) => {}
        }
    }
}

/// Sends sound while the viewer wants it and the owner allows it. Problems with it never end a session.
async fn share_sound(desk: &dyn Desk, gate: &Mutex<Gate>, mut wanted: watch::Receiver<bool>, connection: &Connection) {
    let mut ears: Option<Box<dyn Send>> = None;
    loop {
        let is_shared = *wanted.borrow_and_update() && lock(gate).shares_sound() && desk.has_sound();
        if !is_shared {
            ears = None;
        } else if ears.is_none() {
            let connection = connection.clone();
            let send = move |packet: &[u8]| {
                // Fails between two networks, and nobody misses a moment of sound then.
                let _ = send_sound(&connection, packet);
            };
            ears = desk
                .listen(Box::new(send))
                .inspect_err(|error| tracing::warn!("the sound can't be shared: {error:#}"))
                .ok();
        }
        // Waits longer after a problem, because it probably comes again.
        let pause = if is_shared && ears.is_none() {
            SOUND_PAUSE
        } else {
            LOOK_EVERY
        };
        tokio::select! {
            changed = wanted.changed() => if changed.is_err() {
                std::future::pending().await
            },
            () = tokio::time::sleep(pause) => {}
        }
    }
}

async fn read_wishes(
    mut stream: RecvStream,
    wishes: mpsc::SyncSender<Wish>,
    gate: &Mutex<Gate>,
    (answers, numbers): (&queue::UnboundedSender<ToViewer>, &Mutex<Numbers>),
    wants_sound: &watch::Sender<bool>,
) -> Result<()> {
    let mut last_pong: Option<Instant> = None;
    loop {
        let wish = match read_message(&mut stream).await? {
            ToHost::Choose { screen } => Wish::Screen(screen),
            ToHost::Keyframe => Wish::Keyframe,
            // As good as a key.
            ToHost::Attention if lock(gate).wanted().keyboard => Wish::Attention,
            ToHost::Ping { number } => {
                if last_pong.is_none_or(|at| at.elapsed() > PONG_PAUSE) {
                    last_pong = Some(Instant::now());
                    let numbers = lock(numbers).clone();
                    answers.send(ToViewer::Pong { number, numbers })?;
                }
                continue;
            }
            ToHost::Mode { control } => {
                lock(gate).set_mode(control);
                continue;
            }
            ToHost::Sound { is_wanted } => {
                wants_sound.send_replace(is_wanted);
                continue;
            }
            ToHost::Attention | ToHost::Unknown => continue,
        };
        // More than that at once is nonsense.
        let _ = wishes.try_send(wish);
    }
}

/// Passes on what the viewer does, and says once when it is silent.
async fn read_input(mut stream: RecvStream, actions: queue::Sender<Action>) -> Result<()> {
    loop {
        let reading = read_message(&mut stream);
        tokio::pin!(reading);
        let input = tokio::select! {
            biased;
            input = &mut reading => input,
            () = tokio::time::sleep(SILENCE) => {
                actions.send(Action::Silence).await?;
                reading.await
            }
        };
        actions.send(Action::Do(input?)).await?;
    }
}
