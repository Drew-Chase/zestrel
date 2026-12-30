use std::borrow::Cow;

use gpui_kit::assets::Assets;
use gpui_kit::{App, AssetSource, Result, SharedString};

pub const GLOW: &str = "glow.webp";
pub const WING: &str = "wing.webp";
pub const COMPUTER: &str = "computer.webp";
pub const EXCHANGE: &str = "exchange.webp";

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
        let file: &[u8] = match path {
            GLOW => include_bytes!("../assets/glow.webp"),
            WING => include_bytes!("../assets/wing.webp"),
            COMPUTER => include_bytes!("../assets/computer.webp"),
            EXCHANGE => include_bytes!("../assets/exchange.webp"),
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
