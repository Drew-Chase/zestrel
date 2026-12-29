//! Measures the way of a picture from this screen into a window on it: encoded, decoded and drawn. The window shows
//! itself, so something always changes. `--everything` converts the whole screen instead of only what changed.
//! `--host` only encodes, like a host whose viewer is another computer. Then something else has to move on the screen.

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::num::NonZeroIsize;
    use std::time::{Duration, Instant};

    use anyhow::Context;
    use raw_window_handle::{RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;
    use zestrel_media::{Capture, Changes, Decoder, Encoder, Gpu, Presenter, VideoFormat, displays};

    const SIZE: (u32, u32) = (640, 360);
    let window = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("Zestrel speed test"),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            SIZE.0 as i32,
            SIZE.1 as i32,
            None,
            None,
            Some(GetModuleHandleW(None)?.into()),
            None,
        )?
    };
    let mut handle = Win32WindowHandle::new(NonZeroIsize::new(window.0 as isize).context("no window")?);
    handle.hinstance = NonZeroIsize::new(unsafe { GetModuleHandleW(None)? }.0 as isize);

    let is_given = |option: &str| std::env::args().any(|argument| argument == option);
    let (everything, only_host) = (is_given("--everything"), is_given("--host"));
    let display = displays()?.into_iter().next().context("no monitor")?;
    let mut capture = Capture::new(&display)?;
    let format = VideoFormat::fitting(display.width, display.height, 60);
    let card = capture.vulkan()?;
    let shared = capture.shared(&card)?;
    let mut encoder = Encoder::new(&card, format, 30_000_000)?;
    // Like on another computer.
    let viewer = Gpu::for_showing()?;
    let mut decoder = Decoder::new(&viewer, format)?;
    let screen = RawDisplayHandle::Windows(WindowsDisplayHandle::new());
    let mut presenter = unsafe { Presenter::new(&viewer, screen, RawWindowHandle::Win32(handle))? };

    let mut times = [const { Vec::new() }; 4];
    let (mut share, mut bytes, mut still) = (0., 0, 0);
    let end = Instant::now() + Duration::from_secs(10);
    let interval = Duration::from_micros(16_667);
    while Instant::now() < end {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe { DispatchMessageW(&message) };
        }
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
        let captured = Instant::now();
        let data = encoder.encode(&shared, &changes, false)?;
        let encoded = Instant::now();
        let mut decoded = encoded;
        if !only_host {
            let picture = decoder.decode(&data)?;
            decoded = Instant::now();
            presenter.show(&picture, SIZE)?;
        }
        let shown = Instant::now();
        let steps = [encoded - captured, decoded - encoded, shown - decoded, shown - captured];
        times.iter_mut().zip(steps).for_each(|(times, step)| times.push(step));
        bytes += data.len();
        std::thread::sleep(interval.saturating_sub(start.elapsed()));
    }
    let count = times[0].len();
    anyhow::ensure!(count > 0, "nothing on the screen changed");
    for (name, times) in ["encode", "decode", "show", "together"].into_iter().zip(&mut times) {
        times.sort();
        let at = |percent: usize| times[(count - 1) * percent / 100].as_secs_f64() * 1000.;
        println!(
            "{name:>8}: p50 {:.2} ms, p95 {:.2} ms, p99 {:.2} ms",
            at(50),
            at(95),
            at(99)
        );
    }
    println!(
        "{count} pictures, {still} waits without a change, {:.0}% of the screen changed on average, {:.2} Mbit/s",
        share / count as f64 * 100.,
        bytes as f64 * 8. / 10. / 1e6
    );
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
