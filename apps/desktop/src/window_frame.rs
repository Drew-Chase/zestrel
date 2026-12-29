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

/// A window that draws its own title bar.
pub trait Framed: Sized + 'static {
    /// Whether the mouse was pressed on the title bar and moves the window next.
    fn may_drag_window(&mut self) -> &mut bool;

    /// The close button was clicked.
    fn close(&mut self, window: &mut Window, _: &mut Context<Self>) {
        window.remove_window();
    }
}

impl Framed for Shell {
    fn may_drag_window(&mut self) -> &mut bool {
        &mut self.may_drag_window
    }

    #[cfg(windows)]
    fn close(&mut self, window: &mut Window, _: &mut Context<Self>) {
        match self.stays_in_background() {
            true => crate::background::hide(window),
            false => window.remove_window(),
        }
    }
}

/// A title bar with `content`. Only `handle` moves the window.
pub fn title_bar<T: Framed>(handle: Div, content: Div, window: &mut Window, cx: &mut Context<T>) -> Div {
    let is_drawn_by_system = cfg!(target_os = "linux") && window.window_decorations() == Decorations::Server;
    let has_buttons = !cfg!(target_os = "macos") && !is_drawn_by_system && !is_hyprland();
    let has_traffic_lights = cfg!(target_os = "macos") && !window.is_fullscreen();
    div()
        .flex()
        .flex_none()
        .h(px(HEIGHT))
        .when(has_traffic_lights, |bar| bar.pl(px(TRAFFIC_LIGHTS_WIDTH)))
        .child(moves_window(
            handle.flex().flex_1().min_w_0().h_full().items_center(),
            cx,
        ))
        .child(content)
        .when(has_buttons, |bar| bar.children(window_buttons(window, cx)))
}

impl Shell {
    pub(crate) fn title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let name = div()
            .pl(px(22.))
            .font_family(theme::DISPLAY)
            .font_weight(gpui_kit::FontWeight::BOLD)
            .text_size(px(13.))
            .child(NAME);
        let maker = div().text_size(px(12.)).text_color(theme::haze()).child(MAKER);
        title_bar(div().gap(px(10.)).child(name).child(maker), div(), window, cx)
    }
}

/// There, people arrange and close windows with the keyboard, so windows have no buttons for it.
fn is_hyprland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
}

fn window_buttons<T: Framed>(
    window: &Window,
    cx: &mut Context<T>,
) -> impl Iterator<Item = impl IntoElement + use<T>> + use<T> {
    let supported = window.window_controls();
    let (zoom, zoom_icon) = match window.is_maximized() {
        true => ("Restore", IconName::WindowRestore),
        false => ("Maximize", IconName::WindowMaximize),
    };
    let minimize = supported.minimize.then(|| {
        button("Minimize", IconName::WindowMinimize.path(), WindowControlArea::Min)
            .on_click(|_, window, _| window.minimize_window())
    });
    let zoom = supported
        .maximize
        .then(|| button(zoom, zoom_icon.path(), WindowControlArea::Max).on_click(|_, window, _| window.zoom_window()));
    let close = button("Close", IconName::WindowClose.path(), WindowControlArea::Close)
        .on_click(cx.listener(|view: &mut T, _, window, cx| view.close(window, cx)));
    [minimize, zoom, Some(close)].into_iter().flatten()
}

fn button(label: &'static str, icon: SharedString, area: WindowControlArea) -> gpui_kit::Stateful<Div> {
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
        .child(svg().path(icon).size(px(13.)).text_color(theme::chalk()))
}

/// Windows moves the window itself. The other systems have to be told.
fn moves_window<T: Framed>(area: Div, cx: &mut Context<T>) -> Div {
    let area = area.window_control_area(WindowControlArea::Drag);
    if cfg!(windows) {
        return area;
    }
    let pressed = cx.listener(|view: &mut T, event: &MouseDownEvent, window, _| {
        *view.may_drag_window() = event.click_count == 1;
        if event.click_count == 2 {
            if cfg!(target_os = "macos") {
                window.titlebar_double_click();
            } else if !is_hyprland() {
                window.zoom_window();
            }
        }
    });
    let moved = cx.listener(|view: &mut T, _, window, _| {
        if std::mem::take(view.may_drag_window()) {
            window.start_window_move();
        }
    });
    area.on_mouse_down(MouseButton::Left, pressed)
        .on_mouse_move(moved)
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|view: &mut T, _, _, _| *view.may_drag_window() = false),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|view: &mut T, _, _, _| *view.may_drag_window() = false),
        )
}
