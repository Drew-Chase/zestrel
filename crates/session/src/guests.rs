//! Who may come in. Only computers that the server announced, once, and shortly after that.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use uuid::Uuid;
use zestrel_net::Connection;
use zestrel_protocol::{MAX_VISITORS, Visitor};

/// How long an announced computer may take to connect.
const WELCOME: Duration = Duration::from_secs(60);

/// A computer in a session with this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guest {
    pub device: Uuid,
    pub name: String,
    /// The email address of its account.
    pub owner: String,
}

/// What to do with a computer that was let in.
pub enum Entry {
    Start,
    /// It lost its earlier session, and may take that one's place.
    Replace(Connection),
    /// Someone else is here.
    Busy,
}

#[derive(Default)]
pub struct Guests {
    expected: HashMap<String, (Visitor, Instant)>,
    current: Option<(Guest, Connection)>,
}

impl Guests {
    pub fn expect(&mut self, visitor: Visitor, now: Instant) {
        self.expected.retain(|_, (_, at)| now.duration_since(*at) < WELCOME);
        // The server doesn't announce that many.
        if self.expected.len() < MAX_VISITORS {
            self.expected.insert(visitor.key.clone(), (visitor, now));
        }
    }

    /// Each announcement counts once. The key was proven by the connection.
    fn admit(&mut self, key: &str, now: Instant) -> Option<Visitor> {
        let (visitor, at) = self.expected.remove(key)?;
        (now.duration_since(at) < WELCOME).then_some(visitor)
    }

    /// `None` for a computer that wasn't announced, at least not yet.
    pub fn enter(&mut self, key: &str, connection: &Connection, now: Instant) -> Option<(Guest, Entry)> {
        let visitor = self.admit(key, now)?;
        let guest = Guest {
            device: visitor.device,
            name: visitor.name,
            owner: visitor.owner,
        };
        let entry = match self.current.take_if(|(_, old)| old.close_reason().is_some()) {
            Some(_) => Entry::Start,
            None => match self.current.take() {
                None => Entry::Start,
                Some((old, earlier)) if old.device == guest.device => Entry::Replace(earlier),
                Some(other) => {
                    self.current = Some(other);
                    return Some((guest, Entry::Busy));
                }
            },
        };
        self.current = Some((guest.clone(), connection.clone()));
        Some((guest, entry))
    }

    /// Only if that session wasn't replaced already.
    pub fn leave(&mut self, connection: &Connection) {
        self.current
            .take_if(|(_, current)| current.stable_id() == connection.stable_id());
    }

    /// Forgets a computer, also when it didn't arrive yet, and returns its session.
    pub fn dismiss(&mut self, device: Uuid) -> Option<Connection> {
        self.expected.retain(|_, (visitor, _)| visitor.device != device);
        let current = self.current.as_ref()?;
        (current.0.device == device).then(|| current.1.clone())
    }

    pub fn dismiss_everyone(&mut self) -> Option<Connection> {
        self.expected.clear();
        Some(self.current.as_ref()?.1.clone())
    }

    pub fn list(&self) -> Vec<Guest> {
        self.current.iter().map(|(guest, _)| guest.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announcements_count_once_and_not_forever() {
        let visitor = |device: u128, key: &str| Visitor {
            device: Uuid::from_u128(device),
            key: key.to_owned(),
            name: String::new(),
            owner: String::new(),
        };
        let start = Instant::now();
        let mut guests = Guests::default();
        assert!(guests.admit("a", start).is_none());
        guests.expect(visitor(1, "a"), start);
        assert!(guests.admit("b", start).is_none());
        assert!(guests.admit("a", start).is_some());
        assert!(guests.admit("a", start).is_none());
        guests.expect(visitor(1, "a"), start);
        assert!(guests.admit("a", start + WELCOME).is_none());
        guests.expect(visitor(1, "a"), start);
        assert!(guests.dismiss(Uuid::from_u128(1)).is_none());
        assert!(guests.admit("a", start).is_none());
    }
}
