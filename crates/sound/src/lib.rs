//! Takes the sound that a computer plays, packs it for the network, and plays it on another one.

mod buffer;
mod packets;

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "macos", path = "mac.rs")]
mod system;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use anyhow::Result;

use crate::buffer::Buffer;
use crate::packets::{Packer, Unpacker};

/// Samples in a second, for each of the two channels.
const RATE: u32 = 48_000;
/// What is packed together: 10 ms.
const BLOCK: usize = 480;
/// Left and right, from -1 to 1.
type Sample = [f32; 2];
type Shared<T> = Arc<Mutex<T>>;
type Take = Shared<dyn FnMut(&[Sample]) + Send>;
type Fill = Shared<dyn FnMut(&mut [Sample]) + Send>;

/// Headphones come and go, so this never gives up.
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(1);

/// Whether the sound of this computer can be sent to others.
pub const CAN_RECORD: bool = cfg!(any(windows, target_os = "linux"));

fn lock<T: ?Sized>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A thread that works with the computer's sound until this is dropped.
struct Worker(Arc<AtomicBool>);

impl Worker {
    /// `work` returns when it is told to stop, and also when something about the devices changed.
    fn start(name: &str, mut work: impl FnMut(&AtomicBool) -> Result<()> + Send + 'static) -> Result<Self> {
        let is_over = Arc::<AtomicBool>::default();
        let told = is_over.clone();
        thread::Builder::new().name(name.to_owned()).spawn(move || {
            let mut has_complained = false;
            while !told.load(Ordering::Relaxed) {
                if let Err(error) = work(&told) {
                    // Computers without any sound would fill the log.
                    if !std::mem::replace(&mut has_complained, true) {
                        tracing::info!("there is no sound right now: {error:#}");
                    }
                    thread::sleep(TRY_AGAIN_AFTER);
                }
            }
        })?;
        Ok(Self(is_over))
    }
}

impl Drop for Worker {
    /// Doesn't wait. A sound card that hangs must not keep anything else.
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Listens to what this computer plays, until it is dropped.
pub struct Recorder {
    _worker: Worker,
}

impl Recorder {
    /// `send` gets packets for [`Player::hear`]. There are none while nothing is played.
    pub fn start(mut send: impl FnMut(&[u8]) + Send + 'static) -> Result<Self> {
        let mut packer = Packer::new()?;
        let take: Take = Arc::new(Mutex::new(move |samples: &[Sample]| packer.add(samples, &mut send)));
        let worker = Worker::start("sound", move |is_over| system::record(is_over, &take))?;
        Ok(Self { _worker: worker })
    }
}

/// How loud a [`Player`] is. All clones are the same one.
#[derive(Clone)]
pub struct Volume(Arc<AtomicU32>);

impl Volume {
    /// From 0 to 1.
    pub fn new(volume: f32) -> Self {
        let new = Self(Arc::default());
        new.set(volume);
        new
    }

    pub fn set(&self, volume: f32) {
        self.0.store(volume.clamp(0., 1.).to_bits(), Ordering::Relaxed);
    }

    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// Plays the sound of another computer until it is dropped.
pub struct Player {
    unpacker: Unpacker,
    buffer: Arc<Mutex<Buffer>>,
    volume: Volume,
    /// Starts with the first sound.
    worker: Option<Worker>,
}

impl Player {
    pub fn new(volume: Volume) -> Result<Self> {
        Ok(Self {
            unpacker: Unpacker::new()?,
            buffer: Arc::default(),
            volume,
            worker: None,
        })
    }

    /// Takes a packet from the network, which may be anything.
    pub fn hear(&mut self, packet: &[u8]) {
        let samples = self.unpacker.open(packet);
        if samples.is_empty() {
            return;
        }
        lock(&self.buffer).add(samples);
        if self.worker.is_none() {
            let (buffer, volume) = (self.buffer.clone(), self.volume.clone());
            let fill: Fill = Arc::new(Mutex::new(move |room: &mut [Sample]| {
                lock(&buffer).fill(room, volume.get())
            }));
            self.worker = Worker::start("speakers", move |is_over| system::play(is_over, &fill))
                .inspect_err(|error| tracing::warn!("no sound can be played: {error:#}"))
                .ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;
    use std::sync::mpsc;
    use std::time::Instant;

    use super::*;

    const TONE: f32 = 3000.;

    /// How much of the tone is in this.
    fn strength(samples: &[Sample]) -> f32 {
        let turn = |at: usize| at as f32 * TONE * TAU / RATE as f32;
        let sum = |wave: fn(f32) -> f32| -> f32 {
            let parts = samples.iter().enumerate();
            parts.map(|(at, [left, _])| left * wave(turn(at))).sum()
        };
        sum(f32::sin).hypot(sum(f32::cos)) / samples.len() as f32
    }

    /// Plays a tone so quiet that it bothers nobody, and looks for it in what the computer plays.
    #[test]
    #[ignore = "needs speakers"]
    fn what_is_played_is_heard() {
        let (sender, packets) = mpsc::channel();
        let send = move |packet: &[u8]| sender.send((Instant::now(), packet.to_vec())).unwrap();
        let _recorder = Recorder::start(send).unwrap();
        thread::sleep(Duration::from_millis(300));
        let mut player = Player::new(Volume::new(0.01)).unwrap();
        let samples: Vec<Sample> = (0..RATE)
            .map(|at| [(at as f32 * TONE * TAU / RATE as f32).sin() * 0.5; 2])
            .collect();
        let mut tone = Vec::new();
        Packer::new()
            .unwrap()
            .add(&samples, &mut |packet| tone.push(packet.to_vec()));
        let start = Instant::now();
        for (index, packet) in tone.iter().enumerate() {
            let at = start + Duration::from_millis(10) * index as u32;
            thread::sleep(at.saturating_duration_since(Instant::now()));
            player.hear(packet);
        }
        thread::sleep(Duration::from_millis(200));
        let mut unpacker = Unpacker::new().unwrap();
        let heard: Vec<_> = packets
            .try_iter()
            .map(|(at, packet)| (at.saturating_duration_since(start), strength(unpacker.open(&packet))))
            .collect();
        let found: Vec<_> = heard.iter().filter(|(_, strength)| *strength > 0.0015).collect();
        println!(
            "{} of {} pieces have the tone, from {:?} on",
            found.len(),
            heard.len(),
            found.first()
        );
        assert!(found.len() > 80);
        assert!(found[0].0 < Duration::from_millis(200));
    }
}
