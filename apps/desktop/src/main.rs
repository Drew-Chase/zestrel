#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod account;
mod assets;
mod background;
mod computers;
mod controls;
mod friends;
mod identity;
mod indicator;
mod keyboard;
mod online;
mod pages;
mod security;
mod session;
mod settings;
mod shell;
mod sign_in;
mod theme;
mod video;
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
    #[cfg(windows)]
    let Some(claim) = background::claim() else {
        return;
    };
    gpui_kit::application().with_assets(assets::AppAssets).run(|cx| {
        gpui_kit::init(cx);
        assets::load_fonts(cx);
        theme::apply(cx);
        cx.set_app_identity(APP_ID, NAME);
        open_window(
            #[cfg(windows)]
            claim,
            cx,
        );
    });
}

fn open_window(#[cfg(windows)] claim: background::Claim, cx: &mut App) {
    let settings = Settings::load();
    let system_frame = settings.system_window_frame;
    let options = WindowOptions {
        #[cfg(windows)]
        show: !background::was_started_quietly(),
        ..window_options(NAME, START_SIZE, MIN_SIZE, system_frame, cx)
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| {
            Shell::new(
                settings,
                #[cfg(windows)]
                claim,
                window,
                cx,
            )
        })
    })
    .detach_and_log_err(cx);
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
