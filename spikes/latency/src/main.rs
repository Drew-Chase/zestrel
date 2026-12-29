//! Measures how long a frame takes from screen to screen: capture, NVENC, iroh, GPU decoding, and a native child
//! surface inside a GPUI window. Everything runs on this PC; packets only cross a simulated network.

mod clock;
mod codec;
mod congestion;
mod gpu;
mod link;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use bytes::Bytes;
use clock::{Log, now_us};
use gpui_kit::{
    AppContext, Bounds, Context, IntoElement, ParentElement, Render, Styled, TaskExt, Window, WindowBounds,
    WindowOptions, div, px, rgb, size,
};
use iroh::endpoint::{Connection, QuicTransportConfig, RelayMode, presets};
use iroh::{Endpoint, EndpointAddr};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{ClientToScreen, GetDC, GetPixel, ReleaseDC};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const ALPN: &[u8] = b"zestrel/latency-test";
const HEADER_HEIGHT: i32 = 100;

#[derive(Clone)]
struct Options {
    pattern: bool,
    fps: u32,
    megabits: i64,
    loss: f64,
    delay_ms: f64,
    parity: usize,
    congestion: String,
    seconds: u64,
}

impl Options {
    fn read() -> Result<Self> {
        let mut options = Self {
            pattern: false,
            fps: 60,
            megabits: 30,
            loss: 0.,
            delay_ms: 0.,
            parity: 20,
            congestion: "bbr".into(),
            seconds: 8,
        };
        let mut arguments = std::env::args().skip(1);
        while let Some(name) = arguments.next() {
            let mut value = || arguments.next().with_context(|| format!("{name} needs a value"));
            match name.as_str() {
                "--pattern" => options.pattern = true,
                "--fps" => options.fps = value()?.parse()?,
                "--megabits" => options.megabits = value()?.parse()?,
                "--loss" => options.loss = value()?.parse()?,
                "--delay" => options.delay_ms = value()?.parse()?,
                "--parity" => options.parity = value()?.parse()?,
                "--congestion" => options.congestion = value()?,
                "--seconds" => options.seconds = value()?.parse()?,
                _ => bail!(
                    "options: --pattern --fps N --megabits N --loss PERCENT --delay MS_EACH_WAY --parity PERCENT \
                     --congestion cubic|bbr|fixed --seconds N"
                ),
            }
        }
        Ok(options)
    }
}

/// A window handle that may cross threads. The window outlives every thread using it.
#[derive(Clone, Copy)]
struct Surface(isize);

impl Surface {
    fn window(self) -> HWND {
        HWND(self.0 as *mut _)
    }
}

struct View {
    frames: u32,
}

impl Render for View {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.frames += 1;
        window.request_animation_frame(); // Keeps the screen changing and GPUI busy.
        div()
            .size_full()
            .bg(rgb(0x00FF00FF)) // Magenta: must stay hidden below the header, where the video is.
            .child(
                div()
                    .h(px(40.))
                    .w_full()
                    .bg(rgb(0x202020))
                    .text_color(rgb(0xFFFFFF))
                    .child(format!("GPUI frame {}", self.frames)),
            )
    }
}

/// A child of the GPUI window that covers everything below the header and lets clicks through.
fn create_surface(window: &Window) -> Result<Surface> {
    let handle = HasWindowHandle::window_handle(window)
        .ok()
        .context("no window handle")?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        bail!("not a Win32 window")
    };
    let parent = HWND(handle.hwnd.get() as *mut _);
    unsafe {
        let mut area = RECT::default();
        GetClientRect(parent, &mut area)?;
        let child = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            None,
            WS_CHILD | WS_VISIBLE | WS_DISABLED,
            0,
            HEADER_HEIGHT,
            area.right,
            area.bottom - HEADER_HEIGHT,
            Some(parent),
            None,
            None,
            None,
        )?;
        Ok(Surface(child.0 as isize))
    }
}

/// Whether the picture really is on screen, by reading back its corners.
fn check_pattern(surface: Surface) -> String {
    unsafe {
        let window = surface.window();
        let mut area = RECT::default();
        let _ = GetClientRect(window, &mut area);
        let screen = GetDC(None);
        let mut colors = Vec::new();
        for (x, y) in [(1, 1), (19, 1), (1, 19), (19, 19)] {
            let mut point = POINT {
                x: area.right * x / 20,
                y: area.bottom * y / 20,
            };
            let _ = ClientToScreen(window, &mut point);
            let COLORREF(color) = GetPixel(screen, point.x, point.y);
            colors.push((color & 0xFF, color >> 8 & 0xFF, color >> 16 & 0xFF));
        }
        ReleaseDC(None, screen);
        let correct = colors.iter().zip(gpu::CORNERS).all(|((r, g, b), wanted)| {
            let near = |have: &u32, shift: u32| have.abs_diff(wanted >> shift & 0xFF) < 40;
            near(r, 16) && near(g, 8) && near(b, 0)
        });
        format!(
            "picture on screen: {} {colors:?}",
            if correct { "correct" } else { "WRONG" }
        )
    }
}

fn main() -> Result<()> {
    let options = Options::read()?;
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        let area = WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(800.)), cx));
        let window_options = WindowOptions {
            window_bounds: Some(area),
            ..WindowOptions::default()
        };
        gpui_kit::open_window(window_options, cx, move |window, cx| {
            let surface = create_surface(window).expect("child surface");
            std::thread::spawn(move || {
                let result = measure(options, surface);
                if let Err(error) = &result {
                    eprintln!("failed: {error:#}");
                }
                std::process::exit(i32::from(result.is_err()));
            });
            cx.new(|_| View { frames: 0 })
        })
        .detach_and_log_err(cx);
    });
    Ok(())
}

async fn endpoint(options: &Options, address: &str) -> Result<Endpoint> {
    let transport = QuicTransportConfig::builder()
        .congestion_controller_factory(congestion::named(&options.congestion)?)
        .datagram_send_buffer_size(1_000_000)
        .datagram_receive_buffer_size(Some(4_000_000))
        .build();
    // `Minimal` and no relay: nothing outside this PC is contacted.
    Ok(Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .alpns(vec![ALPN.to_vec()])
        .transport_config(transport)
        .clear_ip_transports()
        .bind_addr(address)?
        .bind()
        .await?)
}

#[tokio::main]
async fn measure(options: Options, surface: Surface) -> Result<()> {
    tokio::time::sleep(Duration::from_millis(700)).await; // Lets the window appear.
    // iroh looks for the shortest path and would go around the proxy. An IPv6-only host and an IPv4-only viewer
    // can only meet through it.
    let host = endpoint(&options, "[::1]:0").await?;
    let viewer = endpoint(&options, "127.0.0.1:0").await?;
    let delay = Duration::from_secs_f64(options.delay_ms / 1000.);
    let proxy = link::Proxy::start(host.bound_sockets()[0], delay, options.loss)?;
    let host_address = EndpointAddr::new(host.id()).with_ip_addr(proxy.address);
    let accept = async { anyhow::Ok(host.accept().await.context("closed")?.await?) };
    let connect = async { anyhow::Ok(viewer.connect(host_address, ALPN).await?) };
    let (to_viewer, to_host) = tokio::try_join!(accept, connect)?;

    let log = Arc::new(Log::default());
    let wants_keyframe = Arc::new(AtomicBool::new(true));
    let keyframes = Arc::new(AtomicU32::new(0));

    let (adapter, output) = gpu::main_display()?;
    let host_gpu = gpu::Gpu::new(&adapter)?;
    let source = match options.pattern {
        true => gpu::Source::pattern(&host_gpu)?,
        false => gpu::Source::screen(&host_gpu, &output)?,
    };
    let video = source.size();
    println!(
        "{}x{} at {} fps, {} Mbit/s, {} ms round trip, {}% loss, {}% parity, {}",
        video.0,
        video.1,
        options.fps,
        options.megabits,
        options.delay_ms * 2.,
        options.loss,
        options.parity,
        options.congestion
    );

    let encoder = codec::Encoder::new(host_gpu, video, options.fps, options.megabits * 1_000_000)?;
    let stop = Arc::new(AtomicBool::new(false));
    let hosting = std::thread::spawn({
        let (options, log, connection) = (options.clone(), Arc::clone(&log), to_viewer.clone());
        let (wants, keyframes, stop) = (Arc::clone(&wants_keyframe), Arc::clone(&keyframes), Arc::clone(&stop));
        move || host_frames(&options, source, encoder, &connection, &log, &wants, &keyframes, &stop)
    });
    tokio::spawn({
        let (connection, wants) = (to_viewer.clone(), Arc::clone(&wants_keyframe));
        async move {
            while connection.read_datagram().await.is_ok() {
                wants.store(true, Ordering::Relaxed);
            }
        }
    });

    let (frames, arrived) = mpsc::channel::<(u32, Vec<u8>)>();
    let viewing = std::thread::spawn({
        let (log, connection) = (Arc::clone(&log), to_host.clone());
        let viewer_gpu = gpu::Gpu::new(&adapter)?;
        move || view_frames(viewer_gpu, surface, video, &arrived, &connection, &log)
    });
    let receiving = tokio::spawn({
        let (log, connection, parity) = (Arc::clone(&log), to_host.clone(), options.parity);
        async move {
            let mut assembler = link::Assembler::default();
            while let Ok(packet) = connection.read_datagram().await {
                if let Some((id, data)) = assembler.add(packet, parity)? {
                    log.update(id, |times| times.received = now_us());
                    if frames.send((id, data)).is_err() {
                        break;
                    }
                }
            }
            anyhow::Ok(assembler.repaired)
        }
    });

    tokio::time::sleep(Duration::from_secs(options.seconds + 1)).await;
    if options.pattern {
        println!("{}", check_pattern(surface));
    }
    stop.store(true, Ordering::Relaxed);
    hosting.join().expect("host thread")?;
    tokio::time::sleep(delay * 2 + Duration::from_millis(100)).await; // Lets the last frames arrive.
    to_host.close(0u32.into(), b"done");
    let repaired = receiving.await??;
    viewing.join().expect("viewer thread")?;

    log.report();
    if proxy.passed.load(Ordering::Relaxed) < 1000 {
        bail!("the connection went around the simulated network, so these numbers mean nothing");
    }
    println!(
        "keyframes {}, frames repaired {repaired}, packets through the simulated network {}, lost {}",
        keyframes.load(Ordering::Relaxed),
        proxy.passed.load(Ordering::Relaxed),
        proxy.lost.load(Ordering::Relaxed)
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn host_frames(
    options: &Options,
    mut source: gpu::Source,
    mut encoder: codec::Encoder,
    connection: &Connection,
    log: &Log,
    wants_keyframe: &AtomicBool,
    keyframes: &AtomicU32,
    stop: &AtomicBool,
) -> Result<()> {
    let interval = Duration::from_secs(1) / options.fps;
    let mut due = Instant::now();
    let mut id = 0;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        let Some((texture, shown)) = source.next()? else {
            continue;
        };
        due = (due + interval).max(Instant::now());
        id += 1;
        let acquired = now_us();
        let keyframe = wants_keyframe.swap(false, Ordering::Relaxed);
        if keyframe {
            keyframes.fetch_add(1, Ordering::Relaxed);
        }
        let Some((encoded_id, data)) = encoder.encode(&texture, id, keyframe)? else {
            eprintln!("the encoder held back frame {id}");
            continue;
        };
        log.update(encoded_id, |times| {
            times.shown_by_source = shown;
            times.acquired = acquired;
            times.encoded = now_us();
            times.bytes = data.len();
        });
        link::send_frame(connection, encoded_id, &data, options.parity)?;
    }
    Ok(())
}

fn is_keyframe(data: &[u8]) -> bool {
    // An IDR slice (type 5) follows a 00 00 01 start code.
    data.windows(4)
        .take(200)
        .any(|w| w[..3] == [0, 0, 1] && w[3] & 0x1F == 5)
}

fn view_frames(
    gpu: gpu::Gpu,
    surface: Surface,
    video: (u32, u32),
    arrived: &mpsc::Receiver<(u32, Vec<u8>)>,
    connection: &Connection,
    log: &Log,
) -> Result<()> {
    let mut area = RECT::default();
    unsafe { GetClientRect(surface.window(), &mut area)? };
    let mut decoder = codec::Decoder::new(&gpu)?;
    let presenter = gpu::Presenter::new(gpu, surface.window(), (area.right as u32, area.bottom as u32), video)?;
    let mut last = 0;
    let mut asked = Instant::now() - Duration::from_secs(1);
    while let Ok((id, data)) = arrived.recv() {
        // After a lost frame the following ones can't be decoded correctly, so wait for a fresh start.
        if id != last + 1 && !is_keyframe(&data) {
            if asked.elapsed() > Duration::from_millis(100) {
                asked = Instant::now();
                let _ = connection.send_datagram(Bytes::from_static(b"keyframe"));
            }
            continue;
        }
        last = id;
        decoder.decode(id, &data, |texture, slice, shown_id| {
            log.update(shown_id, |times| times.decoded = now_us());
            presenter.show(texture, slice)?;
            log.update(shown_id, |times| times.presented = now_us());
            Ok(())
        })?;
    }
    Ok(())
}
