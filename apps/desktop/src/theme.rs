//! The look described in docs/design.md.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Background, Rgba, linear_color_stop, linear_gradient, rgb, rgba};

/// For headings. Everything else uses [`TEXT`].
pub const DISPLAY: &str = "Unbounded";
pub const TEXT: &str = "Figtree";

pub fn ember() -> Rgba {
    rgb(0xff6a3d)
}

pub fn volt() -> Rgba {
    rgb(0x4a5cff)
}

pub fn night() -> Rgba {
    rgb(0x0e0b24)
}

pub fn chalk() -> Rgba {
    rgb(0xf4f4ff)
}

/// Text that matters less.
pub fn haze() -> Rgba {
    rgb(0xc6c5dd)
}

/// Cards let the background shine through, and stay dark enough to read on.
pub fn card() -> Rgba {
    rgba(0x0e0b24b8)
}

pub fn outline() -> Rgba {
    rgba(0xffffff1f)
}

/// Ember turning into the pink on its way to Volt, both deep enough for [`chalk`] text. For what is selected or on.
pub fn sunrise() -> Background {
    linear_gradient(
        135.,
        linear_color_stop(rgb(0xc93a16), 0.),
        linear_color_stop(rgb(0xbe2472), 1.),
    )
}

/// Gives GPUI Kit's own controls, such as text fields, our colors.
pub fn apply(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |kit| {
        kit.colors.background = night().into();
        kit.colors.foreground = chalk().into();
        kit.colors.muted_foreground = rgb(0x8f8dae).into();
        kit.colors.caret = ember().into();
        kit.colors.selection = rgba(0x4a5cff99).into();
        kit.colors.popover = night().into();
        kit.colors.popover_foreground = chalk().into();
        kit.font_family = TEXT.into();
        kit.focus_ring = false;
    });
}
