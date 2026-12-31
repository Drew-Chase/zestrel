//! Pictures of a monitor that come through PipeWire, after the user allowed it in the desktop's own window.

use std::collections::VecDeque;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use ash::vk;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use zestrel_pipewire::pod::{self, Builder, Value};
use zestrel_pipewire::{Buffer, DataKind, Direction, Kept, Options, State};

use super::outputs::Display;
use super::{Change, Pointer, card};
use crate::Changes;
use crate::vulkan::{Differences, Gpu, Image, Outside, readable};

/// How long the first picture may take.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long the graphics card may take to finish a picture.
const DRAWING: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 100_000_000,
};
/// The desktop doesn't have more pictures than that. Older ones are gone.
const MOST_OPEN: usize = 8;

/// PipeWire's numbers for what is said about pictures.
mod numbers {
    pub const TYPE: u32 = 1;
    pub const SUBTYPE: u32 = 2;
    pub const FORMAT: u32 = 0x2_0001;
    pub const MODIFIER: u32 = 0x2_0002;
    pub const SIZE: u32 = 0x2_0003;
    pub const RATE: u32 = 0x2_0004;
    pub const MOST_RATE: u32 = 0x2_0005;
    pub const VIDEO: u32 = 2;
    pub const RAW: u32 = 1;
    pub const RGBX: u32 = 7;
    pub const BGRX: u32 = 8;
    pub const RGBA: u32 = 11;
    pub const BGRA: u32 = 12;
    pub const COUNT: u32 = 1;
    pub const KINDS: u32 = 6;
    pub const IN_MEMORY: i32 = 1 << 1 | 1 << 2;
    pub const ON_CARD: i32 = 1 << 3;
    pub const META_TYPE: u32 = 1;
    pub const META_SIZE: u32 = 2;
    pub const POINTER: u32 = 5;
}
use numbers::*;

/// What PipeWire's thread passes on.
#[derive(Default)]
struct Inbox {
    chosen: Option<Format>,
    frame: Option<Frame>,
    pointer: Option<Pointer>,
    /// Desktops only tell this when it changes.
    is_hidden: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Format {
    number: u32,
    size: (u32, u32),
    /// Only for pictures on the graphics card.
    modifier: Option<u64>,
}

enum Frame {
    OnCard {
        kept: Kept,
        file: OwnedFd,
        offset: u32,
        stride: u32,
    },
    /// In blue, green, red and something else.
    InMemory(Vec<u8>),
}

/// The pictures that are looked at.
enum Shown {
    OnCard { picture: Arc<Image>, _kept: Kept },
    InMemory(Image),
}

impl Shown {
    fn picture(&self) -> &Image {
        match self {
            Self::OnCard { picture, .. } => picture,
            Self::InMemory(picture) => picture,
        }
    }
}

#[derive(Default)]
struct Shared {
    inbox: Mutex<Inbox>,
    news: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, inbox: MutexGuard<'a, Inbox>, limit: Duration) -> MutexGuard<'a, Inbox> {
        let (inbox, _) = (self.news.wait_timeout(inbox, limit)).unwrap_or_else(PoisonError::into_inner);
        inbox
    }
}

pub struct Stream {
    shared: Arc<Shared>,
    format: Format,
    gpu: Gpu,
    differences: Differences,
    /// Pictures of the desktop that are known here, by the number of their file.
    open: VecDeque<(u64, Arc<Image>)>,
    /// Always there, once this was made.
    newest: Option<Shown>,
    is_new: bool,
    /// Ends before the pictures.
    stream: zestrel_pipewire::Stream,
}

impl Stream {
    pub fn new(display: &Display, remote: OwnedFd, node: u32) -> Result<Self> {
        let gpu = match card::of_desktop() {
            Some(card) => Gpu::find(card).context("the graphics card that draws the desktop can't be used for this")?,
            None => Gpu::new()?,
        };
        let formats = offers(|format| readable(&gpu, format, (display.width, display.height)));
        let (shared, stream) = open(remote, node, &formats)?;
        let mut inbox = shared.lock();
        let start = Instant::now();
        while inbox.frame.is_none() {
            if let State::Ended(reason) = stream.state() {
                bail!("the desktop doesn't let this monitor be seen: {reason}");
            }
            ensure!(start.elapsed() < PATIENCE, "the desktop sends no pictures");
            inbox = shared.wait(inbox, Duration::from_millis(100));
        }
        let format = inbox.chosen.context("the desktop sends pictures without a format")?;
        drop(inbox);
        // The video is made for this size.
        ensure!(
            format.size == (display.width, display.height),
            "the monitor has another size than its pictures"
        );
        tracing::debug!("the desktop sends {format:?}");
        let mut this = Self {
            differences: Differences::new(&gpu, format.size)?,
            shared,
            format,
            gpu,
            open: VecDeque::new(),
            newest: None,
            is_new: true,
            stream,
        };
        this.take()?;
        Ok(this)
    }

    pub fn gpu(&self) -> &Gpu {
        &self.gpu
    }

    pub fn picture(&self) -> &Image {
        self.newest.as_ref().expect("there was a first picture").picture()
    }

    pub fn pointer(&self) -> Option<Pointer> {
        self.shared.lock().pointer
    }

    pub fn wait(&mut self, limit: Duration) -> Result<Change> {
        if std::mem::take(&mut self.is_new) {
            let (width, height) = self.format.size;
            return Ok(Change {
                picture: Changes::everything(width, height),
            });
        }
        let end = Instant::now() + limit;
        let mut inbox = self.shared.lock();
        while inbox.frame.is_none() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            inbox = self.shared.wait(inbox, left);
        }
        drop(inbox);
        if let State::Ended(reason) = self.stream.state() {
            bail!("the monitor can't be seen any more: {reason}");
        }
        Ok(Change { picture: self.take()? })
    }

    /// Looks at the picture that waits, and lets go of the one before.
    fn take(&mut self) -> Result<Changes> {
        let mut inbox = self.shared.lock();
        ensure!(inbox.chosen == Some(self.format), "the monitor changed");
        let Some(frame) = inbox.frame.take() else {
            return Ok(Changes::default());
        };
        drop(inbox);
        let new = match frame {
            Frame::InMemory(pixels) => {
                let (width, height) = self.format.size;
                Shown::InMemory(Image::from_pixels(&self.gpu, width, height, &pixels)?)
            }
            Frame::OnCard {
                kept,
                file,
                offset,
                stride,
            } => {
                // It becomes readable when the card has finished drawing.
                let _ = poll(&mut [PollFd::new(&file, PollFlags::IN)], Some(&DRAWING));
                Shown::OnCard {
                    picture: self.find(file, offset, stride)?,
                    _kept: kept,
                }
            }
        };
        let old = self.newest.as_ref().unwrap_or(&new);
        let changes = self.differences.between(old.picture(), new.picture())?;
        self.newest = Some(new);
        Ok(changes)
    }

    /// The desktop uses a few pictures again and again.
    fn find(&mut self, file: OwnedFd, offset: u32, stride: u32) -> Result<Arc<Image>> {
        let number = rustix::fs::fstat(&file)?.st_ino;
        if let Some((_, picture)) = self.open.iter().find(|(known, _)| *known == number) {
            return Ok(picture.clone());
        }
        let outside = Outside {
            file,
            format: vulkan_format(self.format.number).context("unknown pictures")?,
            size: self.format.size,
            modifier: self
                .format
                .modifier
                .context("nobody knows how the picture lies in memory")?,
            offset,
            stride,
        };
        let picture = Arc::new(outside.open(&self.gpu)?);
        if self.open.len() == MOST_OPEN {
            self.open.pop_front();
        }
        self.open.push_back((number, picture.clone()));
        Ok(picture)
    }
}

fn vulkan_format(number: u32) -> Option<vk::Format> {
    match number {
        BGRX | BGRA => Some(vk::Format::B8G8R8A8_UNORM),
        RGBX | RGBA => Some(vk::Format::R8G8B8A8_UNORM),
        _ => None,
    }
}

/// The kinds of pictures that are understood here, the best ones first.
fn offers(modifiers: impl Fn(vk::Format) -> Vec<u64>) -> Vec<Vec<u8>> {
    let offer = |numbers: &[u32], modifiers: Option<Vec<u64>>| {
        let mut offer = Builder::new(pod::FORMAT, pod::ENUM_FORMAT)
            .with(TYPE, &Value::Id(VIDEO))
            .with(SUBTYPE, &Value::Id(RAW))
            .with(FORMAT, &Value::AnyId(numbers.to_vec()));
        if let Some(modifiers) = modifiers {
            let modifiers = modifiers.into_iter().map(|modifier| modifier as i64).collect();
            offer = offer.with_open(MODIFIER, &Value::AnyLong(modifiers));
        }
        offer
            .with(SIZE, &Value::RectangleRange([(1920, 1080), (1, 1), (16_384, 16_384)]))
            .with(RATE, &Value::FractionRange([(0, 1), (0, 1), (1000, 1)]))
            // More than are sent, or the pointer's movement would hold pictures up.
            .with(MOST_RATE, &Value::FractionRange([(240, 1), (1, 1), (1000, 1)]))
            .build()
    };
    let mut offers: Vec<_> = [[BGRX, BGRA], [RGBX, RGBA]]
        .iter()
        .filter_map(|numbers| {
            let modifiers = modifiers(vulkan_format(numbers[0])?);
            (!modifiers.is_empty()).then(|| offer(numbers, Some(modifiers)))
        })
        .collect();
    // Slower, but works when the desktop and the card can't agree.
    offers.push(offer(&[BGRX, BGRA], None));
    offers
}

/// What to say once the format is known.
fn wishes(is_on_card: bool) -> Vec<Vec<u8>> {
    let kinds = if is_on_card { ON_CARD } else { IN_MEMORY };
    // Two are looked at here, while the desktop draws the next one.
    let buffers = Builder::new(pod::BUFFERS, pod::PARAM_BUFFERS)
        .with(COUNT, &Value::IntRange([4, 3, 8]))
        .with(KINDS, &Value::IntFlags(kinds))
        .build();
    // With room for a picture of the pointer.
    let size = |side: i32| (HEAD + BITMAP_HEAD) as i32 + side * side * 4;
    let pointer = Builder::new(pod::META, pod::PARAM_META)
        .with(META_TYPE, &Value::Id(POINTER))
        .with(META_SIZE, &Value::IntRange([size(64), size(1), size(1024)]))
        .build();
    vec![buffers, pointer]
}

fn open(remote: OwnedFd, node: u32, formats: &[Vec<u8>]) -> Result<(Arc<Shared>, zestrel_pipewire::Stream)> {
    let shared = Arc::new(Shared::default());
    let options = Options {
        app: "Zestrel",
        name: "zestrel-screen",
        properties: &[
            ("media.type", "Video"),
            ("media.category", "Capture"),
            ("media.role", "Screen"),
        ],
        direction: Direction::Input,
        remote: Some((remote, node)),
        is_hurried: false,
        formats,
    };
    let (chosen, arrived) = (shared.clone(), shared.clone());
    let stream = zestrel_pipewire::Stream::open(
        options,
        move |about, object, update| {
            if about != pod::CHOSEN_FORMAT {
                return;
            }
            if let Some(format) = read_format(object) {
                chosen.lock().chosen = Some(format);
                update.set(&wishes(format.modifier.is_some()));
            }
        },
        move |buffer| arrived.receive(buffer),
    )?;
    Ok((shared, stream))
}

fn read_format(object: &[u8]) -> Option<Format> {
    let find = |key| pod::properties(object).find(|property| property.key == key);
    let modifier = find(MODIFIER);
    if modifier.is_some_and(|modifier| modifier.is_open()) {
        // The desktop still chooses.
        return None;
    }
    Some(Format {
        number: find(FORMAT)?.number()?,
        size: find(SIZE)?.pair()?,
        modifier: modifier.and_then(|modifier| modifier.longs().first().map(|modifier| *modifier as u64)),
    })
}

impl Shared {
    /// On PipeWire's thread.
    fn receive(&self, mut buffer: Buffer) {
        let mut inbox = self.lock();
        if let Some(meta) = buffer.meta(POINTER) {
            inbox.pointer = read_pointer(meta, &mut inbox.is_hidden);
        }
        let Some(format) = inbox.chosen else { return };
        let Some(data) = buffer.data().next() else { return };
        // Only the pointer moved.
        if data.is_damaged() {
            return;
        }
        let (offset, stride) = data.layout();
        if data.kind() == DataKind::Memory {
            let Some(pixels) = packed(data.read(), format.size, stride) else {
                return;
            };
            if let Some(Frame::OnCard { kept, .. }) = inbox.frame.replace(Frame::InMemory(pixels)) {
                buffer.give_back(kept);
            }
            self.news.notify_one();
            return;
        }
        if data.kind() != DataKind::DmaBuf {
            return;
        }
        let file = unsafe { BorrowedFd::borrow_raw(data.file()) }.try_clone_to_owned();
        let (Ok(file), Ok(stride)) = (file, u32::try_from(stride)) else {
            return;
        };
        if let Some(Frame::OnCard { kept, .. }) = inbox.frame.take() {
            buffer.give_back(kept);
        }
        inbox.frame = Some(Frame::OnCard {
            file,
            offset,
            stride,
            kept: buffer.keep(),
        });
        self.news.notify_one();
    }
}

/// The lines without anything between them.
fn packed(bytes: &[u8], (width, height): (u32, u32), stride: i32) -> Option<Vec<u8>> {
    let (line, stride) = (width as usize * 4, usize::try_from(stride).ok()?);
    if stride < line || line == 0 {
        return None;
    }
    let lines = bytes.chunks(stride).take(height as usize);
    let mut pixels = Vec::with_capacity(line * height as usize);
    for whole in lines {
        pixels.extend(whole.get(..line)?);
    }
    (pixels.len() == line * height as usize).then_some(pixels)
}

/// Bytes before the picture of the pointer is described, and before its pixels.
const HEAD: usize = 28;
const BITMAP_HEAD: usize = 20;

/// `is_hidden` stays as it is when the pointer still looks the same.
fn read_pointer(meta: &[u8], is_hidden: &mut bool) -> Option<Pointer> {
    let number = |at: usize| Some(u32::from_ne_bytes(*meta.get(at..)?.first_chunk()?));
    if number(0)? == 0 {
        return None;
    }
    let bitmap = number(24)? as usize;
    if bitmap != 0 {
        // Its format, its size, the bytes from one line to the next, and where it begins.
        let part = |at: usize| Some(number(bitmap.checked_add(at)?)? as usize);
        let (width, height, stride) = (part(4)?, part(8)?, part(12)?);
        let start = bitmap.checked_add(part(16)?)?;
        let visible = |line: usize| {
            let first = start + line * stride;
            let pixels = meta.get(first..first + width * 4).unwrap_or_default();
            pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0)
        };
        *is_hidden = width > 4096 || height > 4096 || !(0..height).any(visible);
    }
    Some(Pointer {
        x: number(8)? as i32,
        y: number(12)? as i32,
        is_hidden: *is_hidden,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: u32, bitmap: Option<(u32, u32, u8)>) -> Vec<u8> {
        let mut numbers = vec![id, 0, 100, -5_i32 as u32, 0, 0, if bitmap.is_some() { 28 } else { 0 }];
        if let Some((width, height, _)) = bitmap {
            numbers.extend([RGBA, width, height, width * 4, 20]);
        }
        let mut bytes: Vec<u8> = numbers.into_iter().flat_map(u32::to_ne_bytes).collect();
        if let Some((width, height, opacity)) = bitmap {
            bytes.extend([0, 0, 0, opacity].repeat((width * height) as usize));
        }
        bytes
    }

    #[test]
    fn hidden_pointers_are_noticed() {
        let mut is_hidden = false;
        let mut read = |meta: &[u8]| read_pointer(meta, &mut is_hidden);
        let at = |is_hidden| {
            Some(Pointer {
                x: 100,
                y: -5,
                is_hidden,
            })
        };
        assert_eq!(read(&meta(1, None)), at(false));
        assert_eq!(read(&meta(1, Some((2, 2, 0)))), at(true));
        assert_eq!(read(&meta(1, None)), at(true));
        assert_eq!(read(&meta(0, None)), None);
        assert_eq!(read(&meta(1, Some((2, 2, 255)))), at(false));
        assert_eq!(read(&meta(1, Some((0, 0, 0)))), at(true));
        // Whatever is cut off does no harm.
        let whole = meta(1, Some((2, 2, 255)));
        for length in 0..whole.len() {
            read(&whole[..length]);
        }
    }

    /// Without a graphics card. `ZESTREL_STREAM` is the number of a stream of the desktop.
    #[test]
    #[ignore = "needs a desktop that sends its screen"]
    fn pictures_arrive() {
        let node = std::env::var("ZESTREL_STREAM").unwrap().parse().unwrap();
        let folder = std::env::var("XDG_RUNTIME_DIR").unwrap();
        let modifiers = std::env::var("ZESTREL_MODIFIER").map_or(Vec::new(), |one| vec![one.parse().unwrap()]);
        let remote = std::os::unix::net::UnixStream::connect(format!("{folder}/pipewire-0")).unwrap();
        let (shared, stream) = open(remote.into(), node, &offers(|_| modifiers.clone())).unwrap();
        let (start, mut pointer, mut count) = (Instant::now(), None, 0);
        while start.elapsed() < Duration::from_secs(10) {
            let mut inbox = shared.wait(shared.lock(), Duration::from_millis(20));
            if let Some(frame) = inbox.frame.take() {
                count += 1;
                let kind = match &frame {
                    Frame::OnCard { offset, stride, .. } => format!("on the card, {offset}, {stride}"),
                    Frame::InMemory(pixels) => format!("in memory, {} colors", pixels.iter().max().unwrap()),
                };
                println!("{:?} {:?} {kind}", start.elapsed(), inbox.chosen);
            }
            if inbox.pointer != pointer {
                pointer = inbox.pointer;
                println!("{:?} {pointer:?}", start.elapsed());
            }
        }
        assert_eq!(stream.state(), State::Working);
        assert!(count > 0);
    }

    #[test]
    fn lines_are_packed() {
        let bytes: Vec<u8> = (0..24).collect();
        let expected = [&bytes[..8], &bytes[12..20]].concat();
        assert_eq!(packed(&bytes, (2, 2), 12), Some(expected));
        assert_eq!(packed(&bytes, (2, 3), 12), None);
        assert_eq!(packed(&bytes, (4, 1), 12), None);
        assert_eq!(packed(&bytes, (1, 1), -4), None);
    }
}
