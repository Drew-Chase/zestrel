//! PipeWire, which every current desktop uses. It moves the streams along when the user chooses other speakers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::Duration;

use anyhow::Result;
use zestrel_pipewire::pod::{self, Builder, Value};
use zestrel_pipewire::{Direction, Options, State, Stream};

use crate::{BLOCK, Fill, RATE, Sample, Take, lock};

const STRIDE: usize = size_of::<Sample>();
const LOOK_EVERY: Duration = Duration::from_millis(50);

pub fn record(is_over: &AtomicBool, take: &Take) -> Result<()> {
    let take = take.clone();
    let options = Options {
        app: zestrel_brand::NAME,
        name: "zestrel-sound",
        properties: &[
            ("media.type", "Audio"),
            ("media.category", "Capture"),
            ("media.role", "Screen"),
            // What the speakers play, not the microphone.
            ("stream.capture.sink", "true"),
            ("node.latency", &format!("{BLOCK}/{RATE}")),
        ],
        direction: Direction::Input,
        remote: None,
        // Sending may take a moment.
        is_hurried: false,
        formats: &[format()],
    };
    let stream = Stream::open(
        options,
        |_, _, _| {},
        move |mut buffer| {
            if let Some(data) = buffer.data().next() {
                let samples: Vec<Sample> = data.read().as_chunks::<STRIDE>().0.iter().map(read).collect();
                lock(&take)(&samples);
            }
        },
    )?;
    wait(is_over, &stream)
}

pub fn play(is_over: &AtomicBool, fill: &Fill) -> Result<()> {
    let fill = fill.clone();
    let mut samples = Vec::with_capacity(BLOCK * 20);
    let options = Options {
        app: zestrel_brand::NAME,
        name: "zestrel-speakers",
        properties: &[
            ("media.type", "Audio"),
            ("media.category", "Playback"),
            ("media.role", "Game"),
            ("node.latency", &format!("{BLOCK}/{RATE}")),
        ],
        direction: Direction::Output,
        remote: None,
        is_hurried: true,
        formats: &[format()],
    };
    let stream = Stream::open(
        options,
        |_, _, _| {},
        move |mut buffer| {
            // More than wanted would only wait there.
            let wanted = buffer.wanted(RATE).unwrap_or(BLOCK);
            let Some(mut data) = buffer.data().next() else { return };
            data.write(STRIDE, |bytes| {
                let count = wanted.min(bytes.len() / STRIDE);
                samples.resize(count, [0.; 2]);
                lock(&fill)(&mut samples);
                for (place, [left, right]) in bytes.as_chunks_mut::<STRIDE>().0.iter_mut().zip(&samples) {
                    place[..4].copy_from_slice(&left.to_le_bytes());
                    place[4..].copy_from_slice(&right.to_le_bytes());
                }
                count * STRIDE
            });
        },
    )?;
    wait(is_over, &stream)
}

fn wait(is_over: &AtomicBool, stream: &Stream) -> Result<()> {
    while !is_over.load(Ordering::Relaxed) {
        if let State::Ended(reason) = stream.state() {
            anyhow::bail!("PipeWire ended the stream: {reason}");
        }
        sleep(LOOK_EVERY);
    }
    Ok(())
}

fn read(bytes: &[u8; STRIDE]) -> Sample {
    let (sides, _) = bytes.as_chunks::<4>();
    [f32::from_le_bytes(sides[0]), f32::from_le_bytes(sides[1])]
}

/// Left and right as numbers with a point. PipeWire turns everything else into this.
fn format() -> Vec<u8> {
    const TYPE: u32 = 1;
    const SUBTYPE: u32 = 2;
    const FORMAT: u32 = 0x1_0001;
    const SAMPLE_RATE: u32 = 0x1_0003;
    const CHANNELS: u32 = 0x1_0004;
    const POSITIONS: u32 = 0x1_0005;
    const AUDIO: u32 = 1;
    const RAW: u32 = 1;
    const F32_LE: u32 = 0x11B;
    const LEFT_AND_RIGHT: [u32; 2] = [3, 4];
    Builder::new(pod::FORMAT, pod::ENUM_FORMAT)
        .with(TYPE, &Value::Id(AUDIO))
        .with(SUBTYPE, &Value::Id(RAW))
        .with(FORMAT, &Value::Id(F32_LE))
        .with(SAMPLE_RATE, &Value::Int(RATE as i32))
        .with(CHANNELS, &Value::Int(2))
        .with(POSITIONS, &Value::Ids(LEFT_AND_RIGHT.to_vec()))
        .build()
}
