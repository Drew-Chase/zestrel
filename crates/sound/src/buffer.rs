//! Sound that waits to be played. It has to be long enough for the hiccups of the network, and no longer.

use std::collections::VecDeque;

use crate::{BLOCK, Sample};

const SHORTEST: usize = BLOCK * 2;
const START: usize = BLOCK * 3;
const LONGEST: usize = BLOCK * 15;
/// With so much more than wanted, some of it is thrown away.
const TOO_MUCH: usize = BLOCK * 10;
/// With so much more than wanted, it is played a little faster.
const MUCH: usize = BLOCK;
/// For each block that is too much. Nobody hears the difference.
const FASTER: f64 = 0.005;
const FASTEST: f64 = 1.02;
/// After so long without a hiccup, the buffer gets shorter.
const CALM: usize = 48_000 * 10;
/// The end of a sound, not a hiccup.
const SILENT: f32 = 1e-3;

pub struct Buffer {
    samples: VecDeque<Sample>,
    /// How much should wait before anything is played.
    wanted: usize,
    is_filling: bool,
    /// Where the next sample lies between the first two.
    position: f64,
    last: Sample,
    /// Samples since the last hiccup.
    calm: usize,
    has_played: bool,
}

impl Default for Buffer {
    fn default() -> Self {
        Self {
            samples: VecDeque::new(),
            wanted: START,
            is_filling: true,
            position: 0.,
            last: [0.; 2],
            calm: 0,
            has_played: false,
        }
    }
}

impl Buffer {
    pub fn add(&mut self, samples: &[Sample]) {
        self.samples.extend(samples);
        if self.samples.len() > self.wanted + TOO_MUCH {
            let old = self.samples.len() - self.wanted;
            self.samples.drain(..old);
        }
        if self.samples.len() >= self.wanted {
            self.is_filling = false;
        }
    }

    /// Fills all of the room, with silence when there is nothing else.
    pub fn fill(&mut self, room: &mut [Sample], volume: f32) {
        if !std::mem::replace(&mut self.has_played, true) {
            // This waited for the speakers, not for the network.
            let old = self.samples.len().saturating_sub(self.wanted);
            self.samples.drain(..old);
        }
        for place in room {
            *place = self.next().map(|side| side * volume);
        }
    }

    fn next(&mut self) -> Sample {
        if self.is_filling {
            // Fades out instead of stopping with a click.
            self.last = self.last.map(|side| side * 0.98);
            return self.last;
        }
        let (Some(first), second) = (self.samples.front().copied(), self.samples.get(1)) else {
            self.run_dry();
            return self.last;
        };
        let second = second.copied().unwrap_or(first);
        let share = self.position as f32;
        self.last = [0, 1].map(|side| first[side] + (second[side] - first[side]) * share);
        let too_much = self.samples.len().saturating_sub(self.wanted + MUCH);
        self.position += (1. + (too_much.div_ceil(BLOCK)) as f64 * FASTER).min(FASTEST);
        while self.position >= 1. {
            self.position -= 1.;
            self.samples.pop_front();
        }
        self.calm += 1;
        if self.calm > CALM {
            self.calm = 0;
            self.wanted = (self.wanted - BLOCK / 2).max(SHORTEST);
        }
        self.last
    }

    fn run_dry(&mut self) {
        self.is_filling = true;
        self.position = 0.;
        let has_ended = self.last.iter().all(|side| side.abs() < SILENT);
        if !has_ended {
            self.wanted = (self.wanted + BLOCK).min(LONGEST);
            self.calm = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(buffer: &mut Buffer, count: usize) -> Vec<Sample> {
        let mut room = vec![[9.; 2]; count];
        buffer.fill(&mut room, 1.);
        room
    }

    #[test]
    fn waits_for_enough_and_then_plays_everything() {
        let mut buffer = Buffer::default();
        buffer.add(&[[0.5; 2]; BLOCK]);
        assert!(play(&mut buffer, 10).iter().all(|sample| *sample == [0.; 2]));
        buffer.add(&[[0.5; 2]; BLOCK * 2]);
        assert!(play(&mut buffer, START).iter().all(|sample| *sample == [0.5; 2]));
        assert!(play(&mut buffer, BLOCK)[BLOCK - 1][0] < 0.001);
    }

    #[test]
    fn hiccups_make_it_longer_but_the_end_of_a_sound_does_not() {
        let mut buffer = Buffer::default();
        buffer.add(&[[0.5; 2]; START]);
        play(&mut buffer, START + 1);
        assert_eq!(buffer.wanted, START + BLOCK);
        buffer.add(&[[0.; 2]; LONGEST]);
        play(&mut buffer, LONGEST + 1);
        assert_eq!(buffer.wanted, START + BLOCK);
        for _ in 0..100 {
            buffer.add(&[[0.5; 2]; LONGEST]);
            play(&mut buffer, LONGEST * 2);
        }
        assert_eq!(buffer.wanted, LONGEST);
    }

    #[test]
    fn what_is_too_much_goes_away() {
        let mut buffer = Buffer::default();
        // After a pause of the network, everything comes at once.
        buffer.add(&[[0.5; 2]; 48_000]);
        assert_eq!(buffer.samples.len(), START);
        // A clock that runs faster over there doesn't add up.
        for _ in 0..3000 {
            buffer.add(&[[0.5; 2]; BLOCK + 1]);
            play(&mut buffer, BLOCK);
        }
        assert!(buffer.samples.len() < buffer.wanted + MUCH + BLOCK * 2);
        // And without hiccups it gets as short as it may.
        assert!(buffer.wanted < START);
    }
}
