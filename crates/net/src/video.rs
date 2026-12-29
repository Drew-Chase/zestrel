//! Splits pictures into packets, with extra ones that can stand in for lost ones.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use bytes::{Buf, BufMut, Bytes, BytesMut};
use iroh::endpoint::Connection;

use crate::endpoint::QUEUE;

const HEADER: usize = 20;
/// Fits everywhere. Larger ones would be lost on some networks.
const MAX_PACKET: usize = 1200;
const MAX_PICTURE: usize = 8 << 20;
const MAX_SIDE: u16 = 4096;
/// Pictures that are still incomplete. Older ones are given up.
const MAX_WAITING: usize = 4;

/// Describes the picture that a packet belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    /// Counts up, also when the monitor changes.
    pub id: u32,
    pub width: u16,
    pub height: u16,
    pub fps: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub header: FrameHeader,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    header: FrameHeader,
    length: u32,
    /// How many packets the picture needs, and how many are extra.
    count: u16,
    extra: u16,
}

impl Shape {
    fn is_sensible(&self) -> bool {
        let header = self.header;
        let side = |side: u16| side > 0 && side <= MAX_SIDE && side.is_multiple_of(2);
        side(header.width)
            && side(header.height)
            && (1..=1000).contains(&header.fps)
            && (1..=MAX_PICTURE).contains(&(self.length as usize))
            && self.count > 0
            && self.extra <= self.count.saturating_add(8)
            && self.length as usize <= usize::from(self.count) * MAX_PACKET
    }
}

/// How many bytes of video still wait to be sent.
pub fn waiting(connection: &Connection) -> usize {
    QUEUE.saturating_sub(connection.datagram_send_buffer_space())
}

/// `extra_share` says how many packets are added for repairs, from 0 to 1.
pub fn send_frame(connection: &Connection, header: FrameHeader, data: &[u8], extra_share: f64) -> Result<()> {
    let largest = connection.max_datagram_size().context("no datagrams")?;
    let packets = split(header, data, extra_share, largest.min(MAX_PACKET))?;
    connection.send_many_datagrams(&packets)?;
    Ok(())
}

fn split(header: FrameHeader, data: &[u8], extra_share: f64, largest: usize) -> Result<Vec<Bytes>> {
    // The repair code wants even sizes.
    let size = largest.saturating_sub(HEADER) & !1;
    anyhow::ensure!(size > 0, "packets are too small");
    anyhow::ensure!(
        !data.is_empty() && data.len() <= MAX_PICTURE,
        "the picture is too large"
    );
    let count = data.len().div_ceil(size);
    let extra = (count as f64 * extra_share).ceil() as usize;
    let extra = extra.min(count);
    let shape = Shape {
        header,
        length: data.len() as u32,
        count: u16::try_from(count).context("the picture is too large")?,
        extra: extra as u16,
    };
    let mut padded = data.to_vec();
    padded.resize(count * size, 0);
    let repairs = match extra {
        0 => Vec::new(),
        _ => reed_solomon_simd::encode(count, extra, padded.chunks(size))?,
    };
    let pieces = padded.chunks(size).chain(repairs.iter().map(Vec::as_slice));
    let packets = pieces.enumerate().map(|(index, piece)| {
        let mut packet = BytesMut::with_capacity(HEADER + size);
        packet.put_u32(header.id);
        packet.put_u16(header.width);
        packet.put_u16(header.height);
        packet.put_u16(header.fps);
        packet.put_u32(shape.length);
        packet.put_u16(shape.count);
        packet.put_u16(shape.extra);
        packet.put_u16(index as u16);
        packet.put_slice(piece);
        packet.freeze()
    });
    Ok(packets.collect())
}

fn read(mut packet: Bytes) -> Option<(Shape, u16, Bytes)> {
    if packet.len() <= HEADER || packet.len() > MAX_PACKET {
        return None;
    }
    let shape = Shape {
        header: FrameHeader {
            id: packet.get_u32(),
            width: packet.get_u16(),
            height: packet.get_u16(),
            fps: packet.get_u16(),
        },
        length: packet.get_u32(),
        count: packet.get_u16(),
        extra: packet.get_u16(),
    };
    let index = packet.get_u16();
    let fits = usize::from(index) < usize::from(shape.count) + usize::from(shape.extra);
    (shape.is_sensible() && fits).then_some((shape, index, packet))
}

struct Partial {
    shape: Shape,
    size: usize,
    pieces: BTreeMap<u16, Bytes>,
}

/// Puts pictures together again. The packets come from another computer, so nothing about them is believed.
#[derive(Default)]
pub struct Assembler {
    waiting: BTreeMap<u32, Partial>,
    newest: Option<u32>,
    repaired: u32,
}

impl Assembler {
    /// Returns a picture once enough of it arrived. They never go backwards.
    pub fn add(&mut self, packet: Bytes) -> Option<Frame> {
        let (shape, index, piece) = read(packet)?;
        let id = shape.header.id;
        if self.newest.is_some_and(|newest| id <= newest) {
            return None;
        }
        let size = piece.len();
        let partial = self.waiting.entry(id).or_insert_with(|| Partial {
            shape,
            size,
            pieces: BTreeMap::new(),
        });
        if partial.shape != shape || partial.size != size {
            return None;
        }
        partial.pieces.insert(index, piece);
        if partial.pieces.len() < usize::from(shape.count) {
            if self.waiting.len() > MAX_WAITING {
                self.waiting.pop_first();
            }
            return None;
        }
        let done = self.waiting.remove(&id)?;
        self.waiting.retain(|other, _| *other > id);
        self.newest = Some(id);
        let data = self.join(done)?;
        Some(Frame {
            header: shape.header,
            data,
        })
    }

    fn join(&mut self, mut done: Partial) -> Option<Vec<u8>> {
        let count = done.shape.count;
        let repairs = done.pieces.split_off(&count);
        if done.pieces.len() < usize::from(count) {
            let have = done.pieces.iter().map(|(index, piece)| (usize::from(*index), piece));
            let extra = repairs.iter().map(|(index, piece)| (usize::from(index - count), piece));
            let restored = reed_solomon_simd::decode(count.into(), done.shape.extra.into(), have, extra).ok()?;
            let restored = restored
                .into_iter()
                .map(|(index, piece)| (index as u16, Bytes::from(piece)));
            done.pieces.extend(restored);
            self.repaired += 1;
        }
        let mut data = Vec::with_capacity(done.pieces.len() * done.size);
        done.pieces.values().for_each(|piece| data.extend_from_slice(piece));
        let length = done.shape.length as usize;
        (data.len() >= length).then(|| {
            data.truncate(length);
            data
        })
    }

    pub fn repaired(&self) -> u32 {
        self.repaired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(id: u32) -> FrameHeader {
        FrameHeader {
            id,
            width: 1920,
            height: 1080,
            fps: 60,
        }
    }

    fn picture(length: usize) -> Vec<u8> {
        (0..length).map(|at| (at * 7 % 251) as u8).collect()
    }

    #[test]
    fn lost_packets_are_replaced() {
        for (length, lost) in [(1, 0), (5000, 1), (100_000, 15)] {
            let data = picture(length);
            let packets = split(header(1), &data, 0.2, 1200).unwrap();
            let mut assembler = Assembler::default();
            // The first ones are lost, and the others arrive backwards.
            let mut frames = packets[lost..]
                .iter()
                .rev()
                .filter_map(|packet| assembler.add(packet.clone()));
            let frame = frames.next().unwrap();
            assert!(frame.data == data && frame.header == header(1));
            assert_eq!(frames.count(), 0);
        }
    }

    #[test]
    fn pictures_never_go_backwards() {
        let mut assembler = Assembler::default();
        let mut add = |id| {
            let packets = split(header(id), &picture(3000), 0., 1200).unwrap();
            packets.into_iter().filter_map(|packet| assembler.add(packet)).count()
        };
        assert_eq!((add(5), add(4), add(5), add(6)), (1, 0, 0, 1));
    }

    #[test]
    fn nonsense_is_ignored() {
        let mut assembler = Assembler::default();
        let good = split(header(1), &picture(5000), 0.5, 1200).unwrap();
        let mut seed = 1u32;
        for round in 0..50_000 {
            let mut packet = BytesMut::from(&good[round % good.len()][..]);
            for _ in 0..2 {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                packet[seed as usize % HEADER] = (seed >> 16) as u8;
            }
            packet.truncate(packet.len() - (seed >> 8) as usize % 3);
            // Only has to survive, without collecting everything.
            assembler.add(packet.freeze());
            assert!(assembler.waiting.len() <= MAX_WAITING + 1);
        }
    }
}
