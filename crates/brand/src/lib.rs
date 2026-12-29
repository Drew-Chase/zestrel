//! Everything that would change if the product were renamed or moved to another domain.

pub const NAME: &str = "Zestrel";

/// Identifies the app to the operating system. Installed copies depend on it, so it must not change after a release.
pub const APP_ID: &str = if cfg!(debug_assertions) {
    "app.zestrel.desktop.dev"
} else {
    "app.zestrel.desktop"
};

/// Where the API answers.
pub const API_URL: &str = if cfg!(debug_assertions) {
    "http://127.0.0.1:8090"
} else {
    "https://api.zestrel.app"
};

/// Shown next to the name.
pub const MAKER: &str = "A Drew Chase App";
