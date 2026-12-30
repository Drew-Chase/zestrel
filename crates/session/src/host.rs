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
    Connection, Incoming, Input, Network, RecvStream, SendStream, ToHost, ToViewer, close, read_message, write_message,
};
use zestrel_protocol::Visitor;

use crate::guests::{Entry, Guest, Guests};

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

/// The screen and the input of a computer.
pub trait Desk: Send + Sync + 'static {
    /// Sends the screen until the session is over. Runs on a thread of its own.
    fn show(&self, stage: Stage) -> Result<()>;

    /// Does what the viewer did. Runs on another thread, always the same one during a session. Ends with
    /// [`Input::ReleaseAll`].
    fn act(&self, input: Input);

    /// Nothing came from the viewer for a moment, and nobody knows whether keys are still held. On the thread of `act`.
    fn miss_viewer(&self) {}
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
}

impl Stage {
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

struct Shared {
    guests: Mutex<Guests>,
    announced: Notify,
    list: watch::Sender<Vec<Guest>>,
    /// Held by a session until it let go of the screen and every key.
    desk: tokio::sync::Mutex<()>,
}

impl Shared {
    fn guests(&self) -> MutexGuard<'_, Guests> {
        self.guests.lock().unwrap_or_else(PoisonError::into_inner)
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
    pub fn start(network: Network, desk: Arc<dyn Desk>) -> Self {
        let shared = Arc::new(Shared {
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
                        Ok(Some((guest, connection))) => receive(&shared, desk, guest, connection).await,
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

async fn admit(shared: &Shared, incoming: Incoming) -> Result<Option<(Guest, Connection)>> {
    let connection = timeout(GREETING_LIMIT, incoming).await.context("too slow")??;
    // Whoever connected has proven to hold this key.
    let key = HEXLOWER.encode(connection.remote_id().as_bytes());
    let expected = async {
        loop {
            let announced = shared.announced.notified();
            tokio::pin!(announced);
            // From here on no announcement is missed.
            announced.as_mut().enable();
            if let Some(entry) = shared.guests().enter(&key, &connection, Instant::now()) {
                return entry;
            }
            announced.await;
        }
    };
    let Ok((guest, entry)) = timeout(ANNOUNCEMENT_LIMIT, expected).await else {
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
    Ok(Some((guest, connection)))
}

async fn receive(shared: &Shared, desk: Arc<dyn Desk>, guest: Guest, connection: Connection) {
    tracing::info!("{} is connected", guest.name);
    shared.update_list();
    {
        let _desk = shared.desk.lock().await;
        if let Err(error) = run(desk, &connection).await {
            tracing::debug!("the session ended: {error:#}");
        }
    }
    // Without an effect if it's closed already.
    connection.close(close::DONE.into(), b"");
    shared.guests().leave(&connection);
    shared.update_list();
    tracing::info!("{} is gone", guest.name);
}

async fn run(desk: Arc<dyn Desk>, connection: &Connection) -> Result<()> {
    // The viewer opens both, and says something on each at once.
    let streams = async {
        let (sender, receiver) = connection.accept_bi().await?;
        let input = connection.accept_uni().await?;
        anyhow::Ok((sender, receiver, input))
    };
    let (sender, receiver, input) = timeout(GREETING_LIMIT, streams).await.context("too slow")??;
    let (messages, to_send) = queue::unbounded_channel();
    let (wishing, wishes) = mpsc::sync_channel(MOST_WISHES);
    let stage = Stage {
        connection: connection.clone(),
        messages,
        wishes,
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
    let hands = thread::Builder::new().name("input".to_owned()).spawn(move || {
        while let Some(action) = actions.blocking_recv() {
            match action {
                Some(input) => desk.act(input),
                None => desk.miss_viewer(),
            }
        }
        desk.act(Input::ReleaseAll);
    })?;
    // A session is over as soon as one of these is.
    let result = tokio::select! {
        result = send(sender, to_send) => result,
        result = read_wishes(receiver, wishing) => result,
        result = read_input(input, acting) => result,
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

async fn read_wishes(mut stream: RecvStream, wishes: mpsc::SyncSender<Wish>) -> Result<()> {
    loop {
        let wish = match read_message(&mut stream).await? {
            ToHost::Choose { screen } => Wish::Screen(screen),
            ToHost::Keyframe => Wish::Keyframe,
            ToHost::Attention => Wish::Attention,
            ToHost::Unknown => continue,
        };
        // More than that at once is nonsense.
        let _ = wishes.try_send(wish);
    }
}

/// Passes on what the viewer does, and `None` once when it is silent.
async fn read_input(mut stream: RecvStream, actions: queue::Sender<Option<Input>>) -> Result<()> {
    loop {
        let reading = read_message(&mut stream);
        tokio::pin!(reading);
        let input = tokio::select! {
            biased;
            input = &mut reading => input,
            () = tokio::time::sleep(SILENCE) => {
                actions.send(None).await?;
                reading.await
            }
        };
        actions.send(Some(input?)).await?;
    }
}
