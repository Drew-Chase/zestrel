#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod account;
mod assets;
mod computers;
mod controls;
mod friends;
mod identity;
mod online;
mod pages;
mod security;
mod settings;
mod shell;
mod sign_in;
mod theme;
mod window_frame;

use gpui_kit::{
    App, AppContext, Bounds, Pixels, Size, TaskExt, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions,
    point, px, size,
};
use settings::Settings;
use shell::Shell;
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
    gpui_kit::application().with_assets(assets::AppAssets).run(|cx| {
        gpui_kit::init(cx);
        assets::load_fonts(cx);
        theme::apply(cx);
        cx.set_app_identity(APP_ID, NAME);
        open_window(cx);
    });
}

fn open_window(cx: &mut App) {
    let settings = Settings::load();
    let system_frame = settings.system_window_frame;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, START_SIZE, cx))),
        window_min_size: Some(MIN_SIZE),
        app_id: Some(APP_ID.to_owned()),
        titlebar: Some(TitlebarOptions {
            title: Some(NAME.into()),
            appears_transparent: !system_frame,
            traffic_light_position: (!system_frame).then(|| point(px(16.), px(15.))),
        }),
        window_decorations: Some(match system_frame {
            true => WindowDecorations::Server,
            false => WindowDecorations::Client,
        }),
        app_owns_titlebar_drag: !system_frame,
        ..WindowOptions::default()
    };
    gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(settings, window, cx)))
        .detach_and_log_err(cx);
}
