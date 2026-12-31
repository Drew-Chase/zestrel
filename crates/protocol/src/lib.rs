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
    /// Only after the server answered with [`SecondStep`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<LoginCode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginCode {
    /// From [`CodeNeeded`].
    pub id: Option<Uuid>,
    /// From the email or the authenticator app, or a recovery code.
    pub code: String,
}

/// Answers a sign-in with the right password from a place the account hasn't used for 90 days.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondStep {
    pub error: String,
    pub code_needed: CodeNeeded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeNeeded {
    pub source: CodeSource,
    /// Names the code that was sent by email.
    pub id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeSource {
    Email,
    Authenticator,
    /// One that this version doesn't know yet.
    #[serde(other)]
    Unknown,
}

/// How an account is protected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Security {
    /// Without one, codes are sent by email.
    pub has_authenticator: bool,
    /// How many are left.
    pub recovery_codes: i64,
    pub authorized_ips: Vec<AuthorizedIp>,
}

/// A place where signing in takes only the password, until 90 days after the last time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizedIp {
    pub id: Uuid,
    /// An address, or the first half of one for IPv6, such as `2001:db8:1:2::/64`.
    pub ip: String,
    /// In seconds since 1970.
    pub last_login: i64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct StartAuthenticator {
    pub password: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct NewAuthenticator {
    /// For typing into the authenticator app.
    pub secret: String,
    /// The same as a link, for a QR code.
    pub uri: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ConfirmAuthenticator {
    pub code: String,
}

/// Each works once, instead of a code from the authenticator app.
#[derive(Clone, Serialize, Deserialize)]
pub struct RecoveryCodes {
    pub codes: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct RemoveAuthenticator {
    pub password: String,
    /// From the app, or a recovery code.
    pub code: String,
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

/// Lets a computer get a system host. Works once, and for five minutes.
#[derive(Clone, Serialize, Deserialize)]
pub struct HostTicket {
    pub ticket: String,
}

/// The system host of the computer that the ticket is for. Key and signature are in hexadecimal.
#[derive(Clone, Serialize, Deserialize)]
pub struct NewHost {
    pub ticket: String,
    pub key: String,
    /// Of [`host_message`].
    pub signature: String,
}

pub fn host_message(ticket: &str) -> Vec<u8> {
    format!("zestrel host 1\n{ticket}").into_bytes()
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

/// What somebody may use on a computer besides looking at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Control {
    pub mouse: bool,
    pub keyboard: bool,
}

impl Control {
    pub const ALL: Self = Self {
        mouse: true,
        keyboard: true,
    };
    pub const NOTHING: Self = Self {
        mouse: false,
        keyboard: false,
    };

    /// Only what both allow.
    pub fn and(self, other: Self) -> Self {
        Self {
            mouse: self.mouse && other.mouse,
            keyboard: self.keyboard && other.keyboard,
        }
    }
}

/// Before there were limits, everybody could use everything.
impl Default for Control {
    fn default() -> Self {
        Self::ALL
    }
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
    /// Whether it can be controlled right now.
    #[serde(default)]
    pub accepts_sessions: bool,
    /// The friends who may use it, by account.
    pub shared_with: Vec<Uuid>,
    /// Those of them who may not use everything.
    #[serde(default)]
    pub limits: Vec<Limit>,
}

/// What a friend may use on a shared computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limit {
    /// The friend's account.
    pub friend: Uuid,
    pub control: Control,
}

/// How a computer is shared. Apps before there were limits leave this out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub control: Control,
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
    /// Whether it can be controlled right now.
    #[serde(default)]
    pub accepts_sessions: bool,
    /// What the friend lets this account use.
    #[serde(default)]
    pub control: Control,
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

/// Sent over the WebSocket at `/ws`. A computer is online while it is connected there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// Sent at first and after each change.
    Overview(Overview),
    /// The token stopped working.
    SignedOut,
    /// Lets this computer use the relay. Sent at first and again before the pass expires.
    Relay(RelayPass),
    /// Another computer is about to connect to this one, and may.
    Visitor(Visitor),
    /// That computer may no longer use this one. Its session has to end at once.
    Dismiss { device: Uuid },
    /// What that computer may use here has changed. Only for hosts that know limits.
    Limit { device: Uuid, control: Control },
    /// One that this version doesn't know yet.
    #[serde(other)]
    Unknown,
}

/// What a computer sends over its WebSocket. Older servers ignore it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// It can be controlled. Sent again after each change.
    Hosting(Hosting),
    NotHosting,
    /// One that this version doesn't know yet.
    #[serde(other)]
    Unknown,
}

pub const MAX_ADDRESSES: usize = 16;
pub const MAX_VISITORS: usize = 32;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hosting {
    /// Where others may reach it directly, such as `192.168.1.5:41000`.
    pub addresses: Vec<String>,
    /// The computers in a session with it. The server says when one of them may no longer.
    pub visitors: Vec<Uuid>,
    /// It keeps visitors from using what they may not. Others can't be trusted with somebody who is limited.
    #[serde(default)]
    pub knows_limits: bool,
}

/// Admits one computer to the relay for a day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayPass {
    pub url: String,
    pub token: String,
}

/// A computer that may start a session within the next minute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visitor {
    pub device: Uuid,
    /// Its public key. Whoever connects has to prove that they hold it.
    pub key: String,
    pub name: String,
    /// The email address of its account.
    pub owner: String,
    /// What it may use.
    #[serde(default)]
    pub control: Control,
}

/// How to reach a computer that expects a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    /// Its public key. Whoever answers has to prove that they hold it.
    pub key: String,
    pub addresses: Vec<String>,
    pub relay: RelayPass,
}
