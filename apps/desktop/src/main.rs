#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use gpui_kit::{
    App, AppContext, Bounds, Context, IntoElement, ParentElement, Pixels, Render, Size, Styled, TaskExt,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, px, size,
};
use zestrel_brand::{APP_ID, NAME};

const START_SIZE: Size<Pixels> = size(px(1280.), px(720.));
const MIN_SIZE: Size<Pixels> = size(px(800.), px(600.));

struct Home;

impl Render for Home {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(div().text_3xl().child(NAME))
            .child(concat!("Version ", env!("CARGO_PKG_VERSION")))
    }
}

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
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        cx.set_app_identity(APP_ID, NAME);
        open_home(cx);
    });
}

fn open_home(cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, START_SIZE, cx))),
        window_min_size: Some(MIN_SIZE),
        app_id: Some(APP_ID.to_owned()),
        titlebar: Some(TitlebarOptions {
            title: Some(NAME.into()),
            ..TitlebarOptions::default()
        }),
        ..WindowOptions::default()
    };
    gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Home)).detach_and_log_err(cx);
}
