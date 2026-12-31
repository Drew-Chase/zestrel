//! Packs sound for a network that loses packets: each one carries the piece before once more.

use anyhow::Result;
use opus::{Application, Bitrate, Channels, Decoder, Encoder};

use crate::{BLOCK, RATE, Sample};

const BITS_PER_SECOND: i32 = 128_000;
/// Two of them have to fit into one packet.
const LARGEST: usize = 500;
/// The number of the piece, and how long it is.
const HEADER: usize = 6;
/// So much silence is still sent. It tells the other side that the sound ended, not the network.
const LAST_SILENCE: u32 = 30;
/// Below this nobody hears anything.
const SILENT: f32 = 1e-5;
/// Pieces that are made up when they got lost. After more than that, the sound just goes on.
const MOST_MISSING: u32 = 5;

/// Turns sound into packets.
pub struct Packer {
    encoder: Encoder,
    /// Samples that don't fill a piece yet.
    waiting: Vec<f32>,
    number: u32,
    previous: Vec<u8>,
    silent: u32,
}

impl Packer {
    pub fn new() -> Result<Self> {
        let mut encoder = Encoder::new(RATE, Channels::Stereo, Application::LowDelay)?;
        encoder.set_bitrate(Bitrate::Bits(BITS_PER_SECOND))?;
        Ok(Self {
            encoder,
            waiting: Vec::with_capacity(BLOCK * 4),
            number: 0,
            previous: Vec::new(),
            silent: LAST_SILENCE,
        })
    }

    /// Samples are left and right, 48000 of them in a second.
    pub fn add(&mut self, samples: &[Sample], send: &mut dyn FnMut(&[u8])) {
        self.waiting.extend(samples.as_flattened());
        while self.waiting.len() >= BLOCK * 2 {
            let block: Vec<f32> = self.waiting.drain(..BLOCK * 2).collect();
            self.pack(&block, send);
        }
    }

    fn pack(&mut self, block: &[f32], send: &mut dyn FnMut(&[u8])) {
        let is_silent = block.iter().all(|sample| sample.abs() < SILENT);
        self.silent = if is_silent { self.silent.saturating_add(1) } else { 0 };
        if self.silent > LAST_SILENCE {
            return;
        }
        let mut piece = [0; LARGEST];
        let length = match self.encoder.encode_float(block, &mut piece) {
            Ok(length) => length,
            Err(error) => {
                tracing::debug!("a piece of sound can't be packed: {error}");
                return;
            }
        };
        let piece = &piece[..length];
        self.number = self.number.wrapping_add(1);
        let mut packet = Vec::with_capacity(HEADER + length + self.previous.len());
        packet.extend(self.number.to_be_bytes());
        packet.extend((length as u16).to_be_bytes());
        packet.extend(piece);
        packet.extend(&self.previous);
        send(&packet);
        self.previous.clear();
        self.previous.extend(piece);
    }
}

pub struct Unpacker {
    decoder: Decoder,
    newest: Option<u32>,
    samples: Vec<Sample>,
}

impl Unpacker {
    pub fn new() -> Result<Self> {
        Ok(Self {
            decoder: Decoder::new(RATE, Channels::Stereo)?,
            newest: None,
            samples: Vec::new(),
        })
    }

    /// Returns what comes next, with missing pieces filled in. Packets that are late or make no sense give nothing.
    pub fn open(&mut self, packet: &[u8]) -> &[Sample] {
        self.samples.clear();
        let Some((number, piece, previous)) = read(packet) else {
            return &self.samples;
        };
        let missing = match self.newest {
            None => 0,
            Some(newest) if number <= newest => return &self.samples,
            Some(newest) => number - newest - 1,
        };
        self.newest = Some(number);
        if (1..=MOST_MISSING).contains(&missing) {
            for _ in 1..missing {
                // Goes on the way it sounded before.
                self.decode(&[]);
            }
            self.decode(previous);
        }
        self.decode(piece);
        &self.samples
    }

    fn decode(&mut self, piece: &[u8]) {
        let mut block = [0.; BLOCK * 2];
        match self.decoder.decode_float(piece, &mut block, false) {
            Ok(count) => {
                let (samples, _) = block[..count * 2].as_chunks::<2>();
                self.samples.extend(samples);
            }
            Err(error) => tracing::trace!("a piece of sound is unusable: {error}"),
        }
    }
}

/// The number, this piece and the one before.
fn read(packet: &[u8]) -> Option<(u32, &[u8], &[u8])> {
    let (number, rest) = packet.split_first_chunk()?;
    let (length, rest) = rest.split_first_chunk()?;
    let (piece, previous) = rest.split_at_checked(u16::from_be_bytes(*length).into())?;
    let is_sensible = (1..=LARGEST).contains(&piece.len()) && previous.len() <= LARGEST;
    is_sensible.then_some((u32::from_be_bytes(*number), piece, previous))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(blocks: usize) -> Vec<Vec<u8>> {
        let samples: Vec<Sample> = (0..blocks * BLOCK)
            .map(|at| [(at as f32 * 440. * std::f32::consts::TAU / RATE as f32).sin() * 0.5; 2])
            .collect();
        let mut packets = Vec::new();
        let mut packer = Packer::new().unwrap();
        // Systems hand over any number of samples.
        for part in samples.chunks(777) {
            packer.add(part, &mut |packet| packets.push(packet.to_vec()));
        }
        packets
    }

    fn loudness(samples: &[Sample]) -> f32 {
        (samples.iter().map(|[left, _]| left * left).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn one_lost_packet_is_not_heard() {
        let packets = tone(50);
        assert!(packets.iter().all(|packet| packet.len() < 1100));
        let mut unpacker = Unpacker::new().unwrap();
        let mut heard = Vec::new();
        for (_, packet) in packets.iter().enumerate().filter(|(at, _)| at % 7 != 3) {
            heard.extend(unpacker.open(packet));
        }
        assert_eq!(heard.len(), 50 * BLOCK);
        let whole = 0.5 / 2f32.sqrt();
        for part in heard[BLOCK * 5..].chunks(BLOCK) {
            assert!((loudness(part) - whole).abs() < 0.05, "{}", loudness(part));
        }
    }

    #[test]
    fn late_and_senseless_packets_give_nothing() {
        let packets = tone(20);
        let mut unpacker = Unpacker::new().unwrap();
        assert_eq!(unpacker.open(&packets[5]).len(), BLOCK);
        assert!(unpacker.open(&packets[4]).is_empty());
        assert!(unpacker.open(&packets[5]).is_empty());
        // A long gap isn't made up for.
        assert_eq!(unpacker.open(&packets[15]).len(), BLOCK);
        for length in 0..40 {
            for byte in [0, 1, 0x7F, 0xFF] {
                let _ = unpacker.open(&vec![byte; length]);
            }
        }
        let mut cut = packets[16].clone();
        cut.truncate(9);
        let _ = Unpacker::new().unwrap().open(&cut);
    }

    #[test]
    fn silence_ends_the_packets() {
        let mut packer = Packer::new().unwrap();
        let mut count = 0;
        packer.add(&vec![[0.; 2]; BLOCK * 100], &mut |_| count += 1);
        assert_eq!(count, 0);
        packer.add(&vec![[0.1; 2]; BLOCK], &mut |_| count += 1);
        packer.add(&vec![[0.; 2]; BLOCK * 100], &mut |_| count += 1);
        assert_eq!(count, 1 + LAST_SILENCE);
    }
}
