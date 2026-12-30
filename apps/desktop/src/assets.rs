use std::borrow::Cow;

use gpui_kit::assets::Assets;
use gpui_kit::{App, AssetSource, Img, ImgResourceLoader, Resource, Result, SharedString, Styled, Window, img, px};

pub const GLOW: &str = "glow.webp";

/// A picture in several widths, smallest first. GPUI skips pixels when it shrinks one a lot, which makes edges jagged.
pub struct Picture {
    /// Width divided by height.
    shape: f32,
    files: &'static [(u16, &'static str, &'static [u8])],
}

macro_rules! files {
    ($name:literal: $($width:literal)+) => {
        &[$((
            $width,
            concat!($name, "-", $width, ".webp"),
            include_bytes!(concat!("../assets/", $name, "-", $width, ".webp")),
        )),+]
    };
}

pub const WING: Picture = Picture {
    shape: 1.,
    files: files!("wing": 425 600 850 1200),
};
pub const EXCHANGE: Picture = Picture {
    shape: 900. / 560.,
    files: files!("exchange": 84 119 169 239 338 477 675 955),
};

impl Picture {
    /// The picture at this width, from the file that fits the window's pixels best.
    pub fn show(&self, width: f32, window: &Window) -> Img {
        img(self.file(width * window.scale_factor()))
            .w(px(width))
            .h(px(width / self.shape))
    }

    /// The smallest file with at least this many pixels in a row, or the largest one.
    fn file(&self, pixels: f32) -> &'static str {
        let fitting = self.files.iter().find(|(width, ..)| f32::from(*width) >= pixels);
        fitting.or(self.files.last()).map_or("", |(_, name, _)| name)
    }

    /// Reads every file now, so the picture doesn't blink when the window grows and another one takes over.
    pub fn prepare(&self, cx: &mut App) {
        for (_, name, _) in self.files {
            cx.fetch_asset::<ImgResourceLoader>(&Resource::Embedded((*name).into()));
        }
    }
}

pub const COMPUTER_ICON: &str = "computer.svg";
pub const FILES_ICON: &str = "files.svg";
pub const FRIENDS_ICON: &str = "friends.svg";
pub const SETTINGS_ICON: &str = "settings.svg";

/// For the system's own menus and bars.
#[cfg(not(target_os = "macos"))]
pub const ICON: &[u8] = include_bytes!("../assets/icon.png");

const FONTS: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/Unbounded_700Bold.ttf"),
    include_bytes!("../assets/fonts/Unbounded_800ExtraBold.ttf"),
    include_bytes!("../assets/fonts/Figtree_400Regular.ttf"),
    include_bytes!("../assets/fonts/Figtree_600SemiBold.ttf"),
];

/// Our pictures and icons, and the ones GPUI Kit's own controls use.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let mut pictures = WING.files.iter().chain(EXCHANGE.files);
        if let Some((.., file)) = pictures.find(|(_, name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(file)));
        }
        let file: &[u8] = match path {
            GLOW => include_bytes!("../assets/glow.webp"),
            COMPUTER_ICON => include_bytes!("../assets/icons/computer.svg"),
            FILES_ICON => include_bytes!("../assets/icons/files.svg"),
            FRIENDS_ICON => include_bytes!("../assets/icons/friends.svg"),
            SETTINGS_ICON => include_bytes!("../assets/icons/settings.svg"),
            _ => return Assets.load(path),
        };
        Ok(Some(Cow::Borrowed(file)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Assets.list(path)
    }
}

pub fn load_fonts(cx: &App) {
    cx.text_system()
        .add_fonts(FONTS.map(Cow::Borrowed).to_vec())
        .expect("the embedded fonts are valid");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_never_shrunk_much() {
        assert_eq!(EXCHANGE.file(80.), "exchange-84.webp");
        assert_eq!(EXCHANGE.file(84.5), "exchange-119.webp");
        assert_eq!(EXCHANGE.file(5000.), "exchange-955.webp");
        for picture in [WING, EXCHANGE] {
            for pair in picture.files.windows(2) {
                assert!(f32::from(pair[1].0) / f32::from(pair[0].0) < 1.5);
            }
            for (_, name, _) in picture.files {
                assert!(AppAssets.load(name).unwrap().is_some());
            }
        }
    }
}
