//! Our own title bar, where the system doesn't draw one.

use gpui_kit::assets::IconName;
use gpui_kit::{
    Context, Decorations, Div, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, WindowControlArea, div, prelude::FluentBuilder, px, rgba,
    svg,
};
use zestrel_brand::{MAKER, NAME};

use crate::shell::Shell;
use crate::theme;

pub const HEIGHT: f32 = 44.;
const TRAFFIC_LIGHTS_WIDTH: f32 = 72.;

impl Shell {
    pub(crate) fn title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_drawn_by_system = cfg!(target_os = "linux") && window.window_decorations() == Decorations::Server;
        let has_buttons = !cfg!(target_os = "macos") && !is_drawn_by_system;
        let has_traffic_lights = cfg!(target_os = "macos") && !window.is_fullscreen();
        let name = div()
            .pl(px(22.))
            .font_family(theme::DISPLAY)
            .font_weight(gpui_kit::FontWeight::BOLD)
            .text_size(px(13.))
            .child(NAME);
        let maker = div().text_size(px(12.)).text_color(theme::haze()).child(MAKER);
        let handle = div()
            .flex()
            .flex_1()
            .h_full()
            .items_center()
            .gap(px(10.))
            .child(name)
            .child(maker);
        div()
            .flex()
            .flex_none()
            .h(px(HEIGHT))
            .when(has_traffic_lights, |bar| bar.pl(px(TRAFFIC_LIGHTS_WIDTH)))
            .child(moves_window(handle, cx))
            .when(has_buttons, |bar| bar.children(window_buttons(window)))
    }
}

fn window_buttons(window: &Window) -> impl Iterator<Item = impl IntoElement + use<>> + use<> {
    let supported = window.window_controls();
    let (zoom, zoom_icon) = match window.is_maximized() {
        true => ("Restore", IconName::WindowRestore),
        false => ("Maximize", IconName::WindowMaximize),
    };
    let minimize = supported.minimize.then(|| {
        button(
            "Minimize",
            IconName::WindowMinimize.path(),
            WindowControlArea::Min,
            |window| window.minimize_window(),
        )
    });
    let zoom = supported.maximize.then(|| {
        button(zoom, zoom_icon.path(), WindowControlArea::Max, |window| {
            window.zoom_window()
        })
    });
    let close = button(
        "Close",
        IconName::WindowClose.path(),
        WindowControlArea::Close,
        |window| window.remove_window(),
    );
    [minimize, zoom, Some(close)].into_iter().flatten()
}

fn button(
    label: &'static str,
    icon: SharedString,
    area: WindowControlArea,
    act: fn(&mut Window),
) -> gpui_kit::Stateful<Div> {
    let hovered = match area {
        WindowControlArea::Close => rgba(0xe81123ff),
        _ => rgba(0xffffff1f),
    };
    div()
        .id(label)
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .items_center()
        .justify_center()
        .w(px(46.))
        .h_full()
        .hover(move |button| button.bg(hovered))
        .window_control_area(area)
        .on_click(move |_, window, _| act(window))
        .child(svg().path(icon).size(px(13.)).text_color(theme::chalk()))
}

/// Windows moves the window itself. The other systems have to be told.
fn moves_window(area: Div, cx: &mut Context<Shell>) -> Div {
    let area = area.window_control_area(WindowControlArea::Drag);
    if cfg!(windows) {
        return area;
    }
    let pressed = cx.listener(|shell, event: &MouseDownEvent, window, _| {
        shell.may_drag_window = event.click_count == 1;
        if event.click_count == 2 {
            if cfg!(target_os = "macos") {
                window.titlebar_double_click();
            } else {
                window.zoom_window();
            }
        }
    });
    let moved = cx.listener(|shell, _, window, _| {
        if std::mem::take(&mut shell.may_drag_window) {
            window.start_window_move();
        }
    });
    area.on_mouse_down(MouseButton::Left, pressed)
        .on_mouse_move(moved)
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|shell, _, _, _| shell.may_drag_window = false),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|shell, _, _, _| shell.may_drag_window = false),
        )
}
