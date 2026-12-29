//! Measures how long this computer takes to encode and decode its own screen.

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::time::{Duration, Instant};

    use anyhow::Context;
    use zestrel_media::{Capture, Decoder, Encoder, VideoFormat, displays};

    tracing_subscriber::fmt().with_env_filter("debug").init();
    let display = displays()?.into_iter().next().context("no monitor")?;
    let mut capture = Capture::new(&display)?;
    let format = VideoFormat::fitting(display.width, display.height, 60);
    println!("{} {format:?}", display.name);
    let mut encoder = Encoder::new(capture.gpu(), capture.size(), format, 30_000_000)?;
    let mut decoder = Decoder::new(capture.gpu(), format)?;
    let (mut encoded, mut decoded, mut sizes, mut pictures) = (Vec::new(), Vec::new(), Vec::new(), 0);
    for number in 0..300 {
        let start = Instant::now();
        capture.wait(Duration::from_millis(16))?;
        let Some(picture) = capture.picture() else { continue };
        let before = Instant::now();
        let data = encoder.encode(&picture, number % 100 == 0)?;
        encoded.push(before.elapsed());
        sizes.push(data.len());
        let before = Instant::now();
        pictures += usize::from(decoder.decode(&data)?.is_some());
        decoded.push(before.elapsed());
        std::thread::sleep(Duration::from_micros(16_667).saturating_sub(start.elapsed()));
    }
    for (name, times) in [("encode", &mut encoded), ("decode", &mut decoded)] {
        times.sort();
        let at = |percent: usize| times[(times.len() - 1) * percent / 100];
        println!("{name}: p50 {:?}, p95 {:?}, p99 {:?}", at(50), at(95), at(99));
    }
    println!(
        "{} encoded, {pictures} decoded, largest {} bytes",
        sizes.len(),
        sizes.iter().max().context("nothing was captured")?
    );
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
