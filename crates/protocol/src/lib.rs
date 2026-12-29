//! Messages shared by the server and the apps. Older apps stay in use after a server update, so change these with care.

use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MIN_PASSWORD_LENGTH: usize = 10;
pub const MAX_PASSWORD_LENGTH: usize = 128;
pub const MAX_NAME_LENGTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub status: String,
    pub version: String,
}

/// What every failed request answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub error: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Register {
    pub email: String,
    pub password: String,
}

/// Names the code that was sent by email. The same answer is given when none was sent, so nobody can find out who has
/// an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeSent {
    pub id: Uuid,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Verify {
    pub id: Uuid,
    pub code: String,
    pub device: DeviceProof,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Login {
    pub email: String,
    pub password: String,
    pub device: DeviceProof,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Forgot {
    pub email: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Reset {
    pub id: Uuid,
    pub code: String,
    pub password: String,
}

/// Something for a computer to sign, to show that it holds its key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Challenge {
    pub challenge: String,
}

/// The computer someone signs in on. Keys and signatures are in hexadecimal.
#[derive(Clone, Serialize, Deserialize)]
pub struct DeviceProof {
    pub name: String,
    pub system: System,
    pub key: String,
    pub challenge: String,
    /// Of [`proof_message`]. Without it, someone could add another person's computer to their own account.
    pub signature: String,
}

pub fn proof_message(challenge: &str, email: &str) -> Vec<u8> {
    format!("zestrel device 1\n{challenge}\n{}", normalize_email(email)).into_bytes()
}

/// The form in which addresses are stored and compared.
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum System {
    Windows,
    Macos,
    Linux,
    /// One that this version doesn't know yet.
    #[serde(other)]
    Other,
}

impl System {
    pub fn current() -> Self {
        Self::from_name(std::env::consts::OS)
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "windows" => Self::Windows,
            "macos" => Self::Macos,
            "linux" => Self::Linux,
            _ => Self::Other,
        }
    }

    /// The opposite of [`Self::from_name`].
    pub fn name(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
            Self::Other => "other",
        }
    }
}

impl fmt::Display for System {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Windows => "Windows",
            Self::Macos => "macOS",
            Self::Linux => "Linux",
            Self::Other => "another system",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub email: String,
}

/// A signed-in computer. The token works until the computer signs out or is removed.
#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub token: String,
    pub device: Uuid,
    pub account: Account,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: Uuid,
    pub name: String,
    pub system: System,
    pub key: String,
    pub online: bool,
    /// The public address it was last seen at.
    pub address: Option<String>,
    /// In seconds since 1970.
    pub last_seen: i64,
    /// The friends who may use it, by account.
    pub shared_with: Vec<Uuid>,
}

/// A friend's computer that this account may use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedDevice {
    pub id: Uuid,
    /// The friend's email address.
    pub owner: String,
    pub name: String,
    pub system: System,
    pub online: bool,
    /// In seconds since 1970.
    pub last_seen: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Friend {
    pub id: Uuid,
    pub email: String,
}

/// An invitation that waits for an answer, with the address of the other side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRequest {
    pub id: Uuid,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    pub email: String,
}

/// Everything the app shows about an account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overview {
    pub devices: Vec<Device>,
    /// What friends share with this account.
    pub shared: Vec<SharedDevice>,
    pub friends: Vec<Friend>,
    pub received: Vec<FriendRequest>,
    pub sent: Vec<FriendRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rename {
    pub name: String,
}

/// Sent over the WebSocket at `/api/ws`. A computer is online while it is connected there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// Sent at first and after each change.
    Overview(Overview),
    /// The token stopped working.
    SignedOut,
    /// One that this version doesn't know yet.
    #[serde(other)]
    Unknown,
}
