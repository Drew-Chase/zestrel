#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod account;
mod assets;
#[cfg(not(target_os = "macos"))]
mod background;
mod computers;
mod controls;
mod friends;
#[cfg(target_os = "linux")]
mod hyprland;
mod identity;
mod indicator;
#[cfg(not(target_os = "macos"))]
mod keyboard;
mod modes;
mod online;
mod pages;
#[cfg(target_os = "linux")]
mod permission;
#[cfg(not(target_os = "macos"))]
mod pointer;
mod security;
mod session;
mod settings;
mod shell;
mod shortcut_settings;
mod shortcuts;
mod sign_in;
#[cfg(windows)]
mod system_host;
mod theme;
#[cfg(not(target_os = "macos"))]
mod updates;
mod video;
mod window_frame;

use gpui_kit::{
    App, Bounds, Pixels, Size, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, point, px, size,
};
use zestrel_brand::{APP_ID, NAME};

const START_SIZE: Size<Pixels> = size(px(1280.), px(720.));
const MIN_SIZE: Size<Pixels> = size(px(800.), px(600.));

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{NAME} {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("ZESTREL_LOG").unwrap_or_else(|_| "warn,zestrel=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    #[cfg(not(target_os = "macos"))]
    background::wait_for_predecessor();
    #[cfg(not(target_os = "macos"))]
    if let Err(reason) = background::may_start() {
        std::process::exit(reason);
    }
    #[cfg(not(target_os = "macos"))]
    let Some(claim) = background::claim() else {
        return;
    };
    gpui_kit::application().with_assets(assets::AppAssets).run(|cx| {
        gpui_kit::init(cx);
        assets::load_fonts(cx);
        theme::apply(cx);
        cx.set_app_identity(APP_ID, NAME);
        shell::start(
            #[cfg(not(target_os = "macos"))]
            claim,
            cx,
        );
        #[cfg(not(target_os = "macos"))]
        if background::was_started_quietly() {
            return;
        }
        shell::show_main_window(cx);
    });
    // Everything is saved and closed here. NVIDIA's driver would still clean up while other threads work, and crash.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::_exit(0)
    }
}

fn window_options(
    title: &str,
    start: Size<Pixels>,
    smallest: Size<Pixels>,
    system_frame: bool,
    cx: &App,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, start, cx))),
        window_min_size: Some(smallest),
        app_id: Some(APP_ID.to_owned()),
        titlebar: Some(TitlebarOptions {
            title: Some(title.to_owned().into()),
            appears_transparent: !system_frame,
            traffic_light_position: (!system_frame).then(|| point(px(16.), px(15.))),
        }),
        window_decorations: Some(match system_frame {
            true => WindowDecorations::Server,
            false => WindowDecorations::Client,
        }),
        app_owns_titlebar_drag: !system_frame,
        ..WindowOptions::default()
    }
}
