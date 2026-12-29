//! The look described in docs/design.md.

use gpui_kit::{Background, Rgba, linear_color_stop, linear_gradient, rgb, rgba};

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

/// Ember turning into the pink on its way to Volt. For what is selected or on.
pub fn sunrise() -> Background {
    linear_gradient(
        135.,
        linear_color_stop(ember(), 0.),
        linear_color_stop(rgb(0xfe3f80), 1.),
    )
}
