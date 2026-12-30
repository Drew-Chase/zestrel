//! Measures the way of a picture from this screen into a window on it: encoded, decoded and drawn. The window shows
//! itself, so something always changes. `--everything` converts the whole screen instead of only what changed.
//! `--host` only encodes, like a host whose viewer is another computer. Then something else has to move on the screen.
//! Linux always does that. `--screen 1` takes the second monitor.

#[cfg(not(target_os = "macos"))]
fn main() -> anyhow::Result<()> {
    use std::time::{Duration, Instant};

    use anyhow::Context;
    use zestrel_media::{Capture, Changes, Encoder, VideoFormat, displays};

    let arguments: Vec<_> = std::env::args().collect();
    let is_given = |option: &str| arguments.iter().any(|argument| argument == option);
    let everything = is_given("--everything");
    let screen = arguments.iter().skip_while(|argument| *argument != "--screen").nth(1);
    let screen = screen.map_or(Ok(0), |number| number.parse())?;
    #[cfg(windows)]
    let mut viewer = match is_given("--host") {
        true => None,
        false => Some(window::Viewer::new()?),
    };

    let display = displays()?.into_iter().nth(screen).context("no such monitor")?;
    let mut capture = Capture::new(&display)?;
    let format = VideoFormat::fitting(display.width, display.height, 60);
    println!(
        "{} with {}x{}, sent as {}x{}, on {}",
        display.name,
        display.width,
        display.height,
        format.width,
        format.height,
        capture.gpu().name()
    );
    let mut encoder = Encoder::new(capture.gpu(), format, 30_000_000)?;
    #[cfg(windows)]
    if let Some(viewer) = &mut viewer {
        viewer.start(format)?;
    }

    let mut times = [const { Vec::new() }; 4];
    let (mut share, mut bytes, mut still) = (0., 0, 0);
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
        let captured = Instant::now();
        let data = encoder.encode(capture.picture(), &changes, false)?;
        let encoded = Instant::now();
        #[cfg_attr(not(windows), expect(unused_mut))]
        let (mut decoded, mut shown) = (encoded, encoded);
        #[cfg(windows)]
        if let Some(viewer) = &mut viewer {
            (decoded, shown) = viewer.show(&data)?;
        }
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

#[cfg(windows)]
mod window {
    use std::num::NonZeroIsize;
    use std::time::Instant;

    use anyhow::{Context, Result};
    use raw_window_handle::{RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;
    use zestrel_media::{Decoder, Gpu, Presenter, VideoFormat};

    const SIZE: (u32, u32) = (640, 360);

    /// Shows the video, like on another computer.
    pub struct Viewer {
        gpu: Gpu,
        decoder: Option<Decoder>,
        presenter: Presenter,
    }

    impl Viewer {
        pub fn new() -> Result<Self> {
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
            let gpu = Gpu::for_showing()?;
            let screen = RawDisplayHandle::Windows(WindowsDisplayHandle::new());
            Ok(Self {
                presenter: unsafe { Presenter::new(&gpu, screen, RawWindowHandle::Win32(handle))? },
                decoder: None,
                gpu,
            })
        }

        pub fn start(&mut self, format: VideoFormat) -> Result<()> {
            self.decoder = Some(Decoder::new(&self.gpu, format)?);
            Ok(())
        }

        /// Returns when the picture was decoded, and when it was shown.
        pub fn show(&mut self, data: &[u8]) -> Result<(Instant, Instant)> {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message) };
            }
            let picture = self.decoder.as_mut().context("not started")?.decode(data)?;
            let decoded = Instant::now();
            self.presenter.show(&picture, SIZE)?;
            Ok((decoded, Instant::now()))
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {}
