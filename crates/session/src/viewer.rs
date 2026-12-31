//! Watches and controls another computer.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use tokio::sync::mpsc as queue;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use zestrel_net::{
    Assembler, Connection, Cursor, Frame, Input, Network, Numbers as HostNumbers, Packet, RecvStream, Screen,
    SendStream, ToHost, ToViewer, close, link, read_message, sort, write_message,
};
use zestrel_protocol::{Control, Route};

use crate::Ears;

/// Pictures that wait for the decoder. With more it's too slow, and starting over helps.
const MOST_WAITING: usize = 8;
/// The last packets of a picture may arrive after the message about it.
const LATE: Duration = Duration::from_millis(50);
const KEYFRAME_PAUSE: Duration = Duration::from_millis(150);
const GREETING_LIMIT: Duration = Duration::from_secs(10);

/// How often the host hears that keys are still held.
const REMINDER: Duration = Duration::from_millis(50);
/// The way there is only measured while something is sent.
const PING_EVERY: Duration = Duration::from_millis(500);

/// Decodes and shows pictures. Made and used on a thread of its own.
pub trait Show {
    /// `is_late` means that a newer picture waits already, so showing this one is not worth it. After an error only
    /// a keyframe helps.
    fn show(&mut self, frame: &Frame, is_late: bool) -> Result<()>;

    /// Draws the last picture again, because the window changed.
    fn again(&mut self) {}

    /// The name of the graphics card, for people to look at.
    fn card(&self) -> String {
        String::new()
    }
}

enum Work {
    Show(Frame),
    Again,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Connected,
    /// The other computer's monitors, and which one is shown.
    Screens {
        screens: Vec<Screen>,
        shown: String,
    },
    Cursor(Cursor),
    /// [`Visit::ask_attention`] works.
    TakesAttention,
    /// What the other computer can do beyond the first version.
    Offers {
        relative_mouse: bool,
        sound: bool,
    },
    /// Whether a program there holds on to the pointer.
    Lock(bool),
    /// What the owner lets this computer use.
    Allowed(Control),
    /// What nobody needs there right now. The rest has to wait.
    Paused(Control),
    /// The last event.
    Ended(Ended),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// It doesn't answer.
    Unreachable,
    /// It wasn't told about this computer.
    NotExpected,
    /// Someone else is in a session with it.
    Busy,
    ByHost,
    /// Its screen can't be shown.
    HostFailed,
    /// This computer can't show videos.
    NoVideo,
    Lost,
}

/// How a session is going. What is counted, is counted from its start.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    /// How long a packet takes there and back.
    pub round_trip: Duration,
    pub is_relayed: bool,
    /// Bytes on the network, with everything around the video.
    pub sent: u64,
    pub received: u64,
    /// Pictures that were shown.
    pub pictures: u64,
    /// Pictures that could not be decoded.
    pub unusable: u64,
    /// Pictures that lost packets and were restored.
    pub repaired: u32,
    /// The share of this computer's packets that got lost, from 0 to 1.
    pub loss: f64,
    /// The width and height of the video.
    pub size: (u16, u16),
    /// How long it took to decode and show a picture lately, in milliseconds.
    pub show_ms: f32,
    /// The graphics card of this computer.
    pub card: String,
    /// Empty for older hosts.
    pub host: HostNumbers,
}

/// A session with another computer. Ends when it is dropped.
pub struct Visit {
    wishes: queue::UnboundedSender<ToHost>,
    input: queue::UnboundedSender<Input>,
    task: JoinHandle<()>,
    connection: Arc<OnceLock<Connection>>,
    work: mpsc::SyncSender<Work>,
    info: Shared,
    ears: SharedEars,
}

type SharedEars = Arc<Mutex<Option<Ears>>>;

type Shared = Arc<Mutex<Info>>;

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Visit {
    /// `open` makes what shows the pictures. Needs a Tokio runtime.
    pub fn start<S: Show>(
        network: Network,
        route: Route,
        events: queue::UnboundedSender<Event>,
        open: impl FnOnce() -> Result<S> + Send + 'static,
    ) -> Self {
        let (wishes, to_ask) = queue::unbounded_channel();
        let (input, to_do) = queue::unbounded_channel();
        let (work, waiting) = mpsc::sync_channel(MOST_WAITING);
        let work_for_visit = work.clone();
        let connection = Arc::<OnceLock<Connection>>::default();
        let (asking, known) = (wishes.clone(), connection.clone());
        let info = Shared::default();
        let info_for_visit = info.clone();
        let ears = SharedEars::default();
        let ears_for_visit = ears.clone();
        let task = tokio::spawn(async move {
            let ended = match network.connect(&route).await {
                Ok(connection) => {
                    let _ = known.set(connection.clone());
                    let watch = Watch {
                        connection,
                        events: events.clone(),
                        asking,
                        info,
                        ears,
                    };
                    watch.run(open, (work, waiting), to_ask, to_do).await
                }
                Err(error) => {
                    tracing::warn!("no way to that computer: {error:#}");
                    Ended::Unreachable
                }
            };
            let _ = events.send(Event::Ended(ended));
        });
        Self {
            wishes,
            input,
            task,
            connection,
            work: work_for_visit,
            info: info_for_visit,
            ears: ears_for_visit,
        }
    }

    pub fn choose(&self, screen: String) {
        let _ = self.wishes.send(ToHost::Choose { screen });
    }

    /// Presses Ctrl+Alt+Del there.
    pub fn ask_attention(&self) {
        let _ = self.wishes.send(ToHost::Attention);
    }

    /// Asks to use no more than this.
    pub fn use_only(&self, control: Control) {
        let _ = self.wishes.send(ToHost::Mode { control });
    }

    /// Asks for the sound of the other computer, or no longer wants it. Only for hosts that offer it.
    pub fn listen(&self, ears: Option<Ears>) {
        let is_wanted = ears.is_some();
        *lock(&self.ears) = ears;
        let _ = self.wishes.send(ToHost::Sound { is_wanted });
    }

    pub fn act(&self, input: Input) {
        let _ = self.input.send(input);
    }

    /// For sending input from another thread.
    pub fn sender(&self) -> Hands {
        Hands(self.input.clone())
    }

    /// Draws the last picture again.
    pub fn redraw(&self) {
        // If there is no room, new pictures wait anyway.
        let _ = self.work.try_send(Work::Again);
    }

    /// `None` while there is no way to the other computer.
    pub fn info(&self) -> Option<Info> {
        let connection = self.connection.get()?;
        let link = link(connection)?;
        let network = connection.stats();
        Some(Info {
            round_trip: link.round_trip,
            is_relayed: link.is_relayed,
            loss: link.loss,
            sent: network.udp_tx.bytes,
            received: network.udp_rx.bytes,
            ..lock(&self.info).clone()
        })
    }
}

/// Acts on the other computer as long as the session lasts.
pub struct Hands(queue::UnboundedSender<Input>);

impl Hands {
    pub fn act(&self, input: Input) {
        let _ = self.0.send(input);
    }
}

impl Drop for Visit {
    fn drop(&mut self) {
        self.task.abort();
        if let Some(connection) = self.connection.get() {
            connection.close(close::DONE.into(), b"");
        }
    }
}

struct Watch {
    connection: Connection,
    events: queue::UnboundedSender<Event>,
    asking: queue::UnboundedSender<ToHost>,
    info: Shared,
    ears: SharedEars,
}

impl Watch {
    async fn run<S: Show>(
        self,
        open: impl FnOnce() -> Result<S> + Send + 'static,
        (frames, waiting): (mpsc::SyncSender<Work>, mpsc::Receiver<Work>),
        to_ask: queue::UnboundedReceiver<ToHost>,
        to_do: queue::UnboundedReceiver<Input>,
    ) -> Ended {
        let connection = &self.connection;
        let last_good = Arc::<AtomicU32>::default();
        let (good, asking, info) = (last_good.clone(), self.asking.clone(), self.info.clone());
        // Ends when the visit is dropped.
        let (failed, has_failed) = tokio::sync::oneshot::channel();
        let shown = thread::Builder::new().name("video".to_owned()).spawn(move || {
            if let Err(error) = show_all(open, &waiting, &good, &asking, &info) {
                tracing::error!("videos can't be shown: {error:#}");
                let _ = failed.send(());
            }
        });
        if shown.is_err() {
            return Ended::NoVideo;
        }
        let work = async {
            let greeting = async {
                let (mut control, listening) = connection.open_bi().await?;
                let mut input = connection.open_uni().await?;
                // What is typed must not wait for anything.
                input.set_priority(10)?;
                // The host only learns of a stream once something arrives on it.
                write_message(&mut control, &ToHost::Keyframe).await?;
                write_message(&mut input, &Input::ReleaseAll).await?;
                write_message(&mut input, &Input::StillHeld).await?;
                anyhow::Ok((control, listening, input))
            };
            let (control, listening, input) = timeout(GREETING_LIMIT, greeting).await??;
            let _ = self.events.send(Event::Connected);
            tokio::select! {
                result = ask(control, to_ask) => result,
                result = act(input, to_do) => result,
                result = self.listen(listening, &last_good) => result,
                result = watch(connection, frames, &self.info, &self.ears) => result,
                result = ping(&self.asking) => result,
                reason = connection.closed() => Err(reason.into()),
            }
        };
        tokio::select! {
            result = work => if let Err(error) = result {
                tracing::debug!("the session ended: {error:#}");
            },
            Ok(()) = has_failed => {
                connection.close(close::DONE.into(), b"");
                return Ended::NoVideo;
            }
        }
        why(connection)
    }

    async fn listen(&self, mut stream: RecvStream, last_good: &Arc<AtomicU32>) -> Result<()> {
        loop {
            let event = match read_message(&mut stream).await? {
                ToViewer::Screens { screens, shown } => Event::Screens { screens, shown },
                ToViewer::Cursor { cursor } => Event::Cursor(cursor),
                ToViewer::TakesAttention => Event::TakesAttention,
                ToViewer::Offers { relative_mouse, sound } => Event::Offers { relative_mouse, sound },
                ToViewer::Lock { is_locked } => Event::Lock(is_locked),
                ToViewer::Allowed { control } => Event::Allowed(control),
                ToViewer::Paused { control } => Event::Paused(control),
                ToViewer::Pong { numbers, .. } => {
                    lock(&self.info).host = numbers;
                    continue;
                }
                ToViewer::Still { frame } => {
                    let (last_good, asking) = (last_good.clone(), self.asking.clone());
                    tokio::spawn(async move {
                        sleep(LATE).await;
                        if last_good.load(Ordering::Relaxed) < frame {
                            let _ = asking.send(ToHost::Keyframe);
                        }
                    });
                    continue;
                }
                ToViewer::Unknown => continue,
            };
            let _ = self.events.send(event);
        }
    }
}

async fn ask(mut stream: SendStream, mut wishes: queue::UnboundedReceiver<ToHost>) -> Result<()> {
    while let Some(wish) = wishes.recv().await {
        write_message(&mut stream, &wish).await?;
    }
    Ok(())
}

async fn ping(asking: &queue::UnboundedSender<ToHost>) -> Result<()> {
    for number in 0.. {
        asking.send(ToHost::Ping { number })?;
        sleep(PING_EVERY).await;
    }
    Ok(())
}

async fn act(mut stream: SendStream, mut inputs: queue::UnboundedReceiver<Input>) -> Result<()> {
    let mut waiting = Vec::new();
    let mut held = BTreeSet::new();
    loop {
        let count = match held.is_empty() {
            true => inputs.recv_many(&mut waiting, 64).await,
            false => match timeout(REMINDER, inputs.recv_many(&mut waiting, 64)).await {
                Ok(count) => count,
                Err(_) => {
                    write_message(&mut stream, &Input::StillHeld).await?;
                    continue;
                }
            },
        };
        if count == 0 {
            return Ok(());
        }
        for input in newest(&waiting) {
            match input {
                Input::Key { key, is_down: true } => drop(held.insert(key)),
                Input::Key { key, is_down: false } => drop(held.remove(&key)),
                Input::ReleaseAll => held.clear(),
                _ => {}
            }
            write_message(&mut stream, &input).await?;
        }
        waiting.clear();
    }
}

/// After a pause of the network, only the newest place of the pointer matters. Distances add up instead.
fn newest(waiting: &[Input]) -> Vec<Input> {
    let mut result: Vec<Input> = Vec::with_capacity(waiting.len());
    for input in waiting {
        match (result.last_mut(), *input) {
            (Some(last @ Input::Move { .. }), new @ Input::Move { .. }) => *last = new,
            (Some(Input::MoveBy { x, y }), Input::MoveBy { x: more_x, y: more_y }) => {
                (*x, *y) = (x.saturating_add(more_x), y.saturating_add(more_y));
            }
            (_, new) => result.push(new),
        }
    }
    result
}

async fn watch(
    connection: &Connection,
    frames: mpsc::SyncSender<Work>,
    info: &Mutex<Info>,
    ears: &Mutex<Option<Ears>>,
) -> Result<()> {
    let mut assembler = Assembler::default();
    loop {
        let packet = match sort(connection.read_datagram().await?) {
            Packet::Video(packet) => packet,
            Packet::Sound(packet) => {
                if let Some(ears) = &mut *lock(ears) {
                    ears(&packet);
                }
                continue;
            }
        };
        if let Some(frame) = assembler.add(packet) {
            lock(info).repaired = assembler.repaired();
            // A missing one is noticed by the decoder, which then asks for a keyframe.
            let _ = frames.try_send(Work::Show(frame));
        }
    }
}

fn show_all<S: Show>(
    open: impl FnOnce() -> Result<S>,
    waiting: &mpsc::Receiver<Work>,
    last_good: &AtomicU32,
    asking: &queue::UnboundedSender<ToHost>,
    info: &Shared,
) -> Result<()> {
    let mut show = open()?;
    lock(info).card = show.card();
    let mut numbers = Numbers::new();
    let mut asked: Option<Instant> = None;
    let mut next = waiting.recv().ok();
    while let Some(work) = next.take() {
        let newer = waiting.try_recv().ok();
        let Work::Show(frame) = work else {
            show.again();
            next = newer.or_else(|| waiting.recv().ok());
            continue;
        };
        let start = Instant::now();
        let result = show.show(&frame, matches!(newer, Some(Work::Show(_))));
        numbers.add(&frame, start.elapsed(), result.is_ok());
        {
            let mut info = lock(info);
            info.size = (frame.header.width, frame.header.height);
            match result.is_ok() {
                true => info.pictures += 1,
                false => info.unusable += 1,
            }
            info.show_ms += (start.elapsed().as_secs_f32() * 1000. - info.show_ms) * 0.1;
        }
        match result {
            Ok(()) => last_good.store(frame.header.id, Ordering::Relaxed),
            Err(error) => {
                tracing::debug!("picture {} is unusable: {error:#}", frame.header.id);
                if asked.is_none_or(|at| at.elapsed() > KEYFRAME_PAUSE) {
                    asked = Some(Instant::now());
                    let _ = asking.send(ToHost::Keyframe);
                }
            }
        }
        next = newer.or_else(|| waiting.recv().ok());
    }
    Ok(())
}

/// Goes into the log every few seconds, for finding out why a session is slow.
struct Numbers {
    since: Instant,
    pictures: u32,
    unusable: u32,
    bytes: usize,
    slowest: Duration,
}

impl Numbers {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            pictures: 0,
            unusable: 0,
            bytes: 0,
            slowest: Duration::ZERO,
        }
    }

    fn add(&mut self, frame: &Frame, time: Duration, is_good: bool) {
        self.pictures += 1;
        self.unusable += u32::from(!is_good);
        self.bytes += frame.data.len();
        self.slowest = self.slowest.max(time);
        let seconds = self.since.elapsed().as_secs_f64();
        if seconds > 5. {
            tracing::debug!(
                "{} pictures in {seconds:.1} s, {} unusable, {:.1} Mbit/s, {:.1} ms to show the slowest",
                self.pictures,
                self.unusable,
                self.bytes as f64 * 8. / seconds / 1e6,
                self.slowest.as_secs_f64() * 1000.,
            );
            *self = Self::new();
        }
    }
}

fn why(connection: &Connection) -> Ended {
    use zestrel_net::ConnectionError;
    let Some(ConnectionError::ApplicationClosed(reason)) = connection.close_reason() else {
        connection.close(close::DONE.into(), b"");
        return Ended::Lost;
    };
    match u32::try_from(reason.error_code.into_inner()) {
        Ok(close::NOT_EXPECTED) => Ended::NotExpected,
        Ok(close::BUSY) => Ended::Busy,
        Ok(close::ENDED_BY_HOST | close::DONE) => Ended::ByHost,
        Ok(close::FAILED) => Ended::HostFailed,
        _ => Ended::Lost,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_movement_gets_lost_after_a_pause() {
        let (place, distance) = (|x| Input::Move { x, y: 0 }, |x| Input::MoveBy { x, y: -x });
        let key = Input::Key { key: 4, is_down: true };
        let waiting = [
            place(1),
            place(2),
            distance(3),
            distance(-5),
            key,
            distance(7),
            place(8),
        ];
        assert_eq!(newest(&waiting), [place(2), distance(-2), key, distance(7), place(8)]);
        assert_eq!(
            newest(&[distance(i32::MAX), distance(1)])[0],
            Input::MoveBy {
                x: i32::MAX,
                y: i32::MIN
            }
        );
    }
}
