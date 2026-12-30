//! What a host and a viewer tell each other. Apps of different versions talk to each other, so change these with care.

use serde::{Deserialize, Serialize};

/// From the viewer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToHost {
    /// Show this monitor instead.
    Choose { screen: String },
    /// A picture is missing. Only one that needs no earlier picture helps.
    Keyframe,
    /// Do what Ctrl+Alt+Del does. Only for hosts that said [`ToViewer::TakesAttention`].
    Attention,
    /// One that this version doesn't know yet.
    #[serde(other)]
    Unknown,
}

/// From the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToViewer {
    /// All monitors, and the one that is shown. Sent at first and after each change.
    Screens {
        screens: Vec<Screen>,
        shown: String,
    },
    Cursor {
        cursor: Cursor,
    },
    /// This host can do what Ctrl+Alt+Del does.
    TakesAttention,
    /// Nothing moves any more, and this was the last picture. Otherwise nobody would notice that it was lost.
    Still {
        frame: u32,
    },
    /// One that this version doesn't know yet.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screen {
    /// Stays the same while the monitor is connected.
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub is_main: bool,
}

/// What the mouse pointer looks like. The viewer draws it, so it follows the hand at once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cursor {
    Hidden,
    Text,
    Hand,
    Cross,
    Move,
    NotAllowed,
    ResizeHorizontal,
    ResizeVertical,
    /// From the upper left to the lower right.
    ResizeFalling,
    ResizeRising,
    /// Also one that this version doesn't know yet.
    #[default]
    #[serde(other)]
    Arrow,
}

/// What the viewer does with mouse and keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Input {
    /// To a place on the shown monitor, from 0 to 65535 in both directions.
    Move {
        x: u16,
        y: u16,
    },
    Button {
        button: MouseButton,
        is_down: bool,
    },
    /// In parts of 120 for each step of a wheel, to the right and up.
    Scroll {
        x: i16,
        y: i16,
    },
    /// A key by its place on the keyboard, as USB numbers it (usage page 7).
    Key {
        key: u16,
        is_down: bool,
    },
    /// Nothing is held any more, for example because the window lost the keyboard.
    ReleaseAll,
    /// Keys are still held. Sent often while they are, so the host notices when the network stands still and doesn't repeat
    /// a key that was let go long ago. Also sent once at first, by viewers that do this.
    StillHeld,
    /// One that this version doesn't know yet.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_messages_are_not_an_error() {
        let read = serde_json::from_str::<ToHost>(r#"{"type":"dance","to":"music"}"#);
        assert_eq!(read.unwrap(), ToHost::Unknown);
        let read = serde_json::from_str::<ToViewer>(r#"{"type":"cursor","cursor":"dragon"}"#);
        assert_eq!(read.unwrap(), ToViewer::Cursor { cursor: Cursor::Arrow });
        let read = serde_json::from_str::<Input>(r#"{"type":"move","x":1,"y":65535}"#);
        assert_eq!(read.unwrap(), Input::Move { x: 1, y: 65535 });
        assert!(serde_json::from_str::<Input>(r#"{"type":"move","x":1,"y":65536}"#).is_err());
    }
}
