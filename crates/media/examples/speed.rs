//! Measures how long this computer takes to encode its own screen while something small changes, like a session would:
//! frames without changes are skipped, and only changed areas are converted.

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::time::{Duration, Instant};

    use anyhow::Context;
    use zestrel_media::{Capture, Changes, Decoder, VideoFormat, displays, vulkan};

    let everything = std::env::args().any(|argument| argument == "--everything");
    let display = displays()?.into_iter().next().context("no monitor")?;
    let mut capture = Capture::new(&display)?;
    let format = VideoFormat::fitting(display.width, display.height, 60);
    let card = capture.vulkan()?;
    let shared = capture.shared(&card)?;
    let mut encoder = vulkan::Encoder::new(&card, format, 30_000_000)?;
    let mut decoder = Decoder::new(capture.gpu(), format)?;
    let (mut times, mut share, mut bytes, mut decoded, mut still) = (Vec::new(), 0., 0, 0, 0);
    let end = Instant::now() + Duration::from_secs(10);
    let interval = Duration::from_micros(16_667);
    while Instant::now() < end {
        let start = Instant::now();
        let mut changes = capture.wait(interval)?.picture;
        if changes.is_empty() {
            still += 1;
            continue;
        }
        if everything {
            changes = Changes::everything(display.width, display.height);
        }
        let area = |area: &zestrel_media::Area| f64::from((area.right - area.left) * (area.bottom - area.top));
        share += changes.areas().iter().map(area).sum::<f64>() / f64::from(display.width * display.height);
        let before = Instant::now();
        let data = encoder.encode(&shared, &changes, false)?;
        times.push(before.elapsed());
        bytes += data.len();
        decoded += usize::from(decoder.decode(&data)?.is_some());
        std::thread::sleep(interval.saturating_sub(start.elapsed()));
    }
    let count = times.len();
    anyhow::ensure!(count > 0, "nothing on the screen changed");
    times.sort();
    let at = |percent: usize| times[(count - 1) * percent / 100];
    println!(
        "encode: p50 {:?}, p95 {:?}, p99 {:?}, longest {:?}",
        at(50),
        at(95),
        at(99),
        at(100)
    );
    println!(
        "{count} pictures ({decoded} decoded), {still} waits without a change, {:.0}% of the screen changed on average, \
         {:.2} Mbit/s",
        share / count as f64 * 100.,
        bytes as f64 * 8. / 10. / 1e6
    );
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
