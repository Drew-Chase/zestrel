//! What a host and a viewer tell each other. Apps of different versions talk to each other, so change these with care.

use serde::{Deserialize, Serialize};
use zestrel_protocol::Control;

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
    /// Sent all the time, because the way is only measured while something is sent. Answered with [`ToViewer::Pong`].
    Ping { number: u32 },
    /// What the viewer wants to use. Everything until it says something else.
    Mode { control: Control },
    /// Whether to send sound. Not before this. Only for hosts that offered it.
    Sound { is_wanted: bool },
    /// One that this version doesn't know yet.
    #[serde(other)]
    Unknown,
}

/// From the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// What this host can do beyond the first version.
    Offers {
        /// [`Input::MoveBy`] works.
        #[serde(default)]
        relative_mouse: bool,
        #[serde(default)]
        sound: bool,
    },
    /// A program took the pointer for itself, like games do. Only relative movement makes sense until it lets go.
    Lock {
        is_locked: bool,
    },
    /// What the owner lets this viewer use. Everything until the host says something else.
    Allowed {
        control: Control,
    },
    /// What has to wait because somebody uses the host itself.
    Paused {
        control: Control,
    },
    Pong {
        number: u32,
        #[serde(default)]
        numbers: Numbers,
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

/// How the host is doing. Only for people to look at.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Numbers {
    /// The name of the graphics card.
    pub card: String,
    /// How long it took to encode a picture lately, in milliseconds.
    pub encode_ms: f32,
    /// How much video may be sent, in bits per second.
    pub bits_per_second: u32,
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
    /// By a distance, as the mouse measured it, to the right and down. For programs that hold on to the pointer. Only for
    /// hosts that offered it.
    MoveBy {
        x: i32,
        y: i32,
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
