// Which computers are connected right now. Kept in memory, so there can only be one API process.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
	/// The account's list of computers is no longer the same.
	Changed,
	/// The computer signed out or was removed.
	SignedOut,
	/// It connected again, so this connection is a leftover.
	Replaced,
}

struct Connection {
	number: u64,
	events: UnboundedSender<Event>,
}

#[derive(Default)]
struct Connected {
	last_number: u64,
	users: HashMap<Uuid, HashMap<Uuid, Connection>>,
}

#[derive(Clone, Default)]
pub struct Presence(Arc<Mutex<Connected>>);

impl Presence {
	/// Marks a computer as online for as long as the returned value lives.
	pub fn connect(&self, user: Uuid, device: Uuid) -> (Online, UnboundedReceiver<Event>) {
		let (events, receiver) = unbounded_channel();
		let number = {
			let mut connected = self.lock();
			connected.last_number += 1;
			let number = connected.last_number;
			let before = connected
				.users
				.entry(user)
				.or_default()
				.insert(device, Connection { number, events });
			if let Some(before) = before {
				let _ = before.events.send(Event::Replaced);
			}
			number
		};
		self.changed(user);
		let online = Online {
			presence: self.clone(),
			user,
			device,
			number,
		};
		(online, receiver)
	}

	pub fn is_online(&self, user: Uuid, device: Uuid) -> bool {
		self.lock()
			.users
			.get(&user)
			.is_some_and(|devices| devices.contains_key(&device))
	}

	/// Tells every connected computer of an account to look again.
	pub fn changed(&self, user: Uuid) {
		for connection in self.lock().users.get(&user).into_iter().flat_map(HashMap::values) {
			let _ = connection.events.send(Event::Changed);
		}
	}

	pub fn signed_out(&self, user: Uuid, device: Uuid) {
		if let Some(connection) = self.lock().users.get(&user).and_then(|devices| devices.get(&device)) {
			let _ = connection.events.send(Event::SignedOut);
		}
		self.changed(user);
	}

	fn lock(&self) -> MutexGuard<'_, Connected> {
		self.0.lock().unwrap_or_else(|e| e.into_inner())
	}
}

pub struct Online {
	presence: Presence,
	user: Uuid,
	device: Uuid,
	number: u64,
}

impl Drop for Online {
	fn drop(&mut self) {
		{
			let mut connected = self.presence.lock();
			let Some(devices) = connected.users.get_mut(&self.user) else {
				return;
			};
			// A newer connection of the same computer keeps it online.
			if devices
				.get(&self.device)
				.is_none_or(|connection| connection.number != self.number)
			{
				return;
			}
			devices.remove(&self.device);
			if devices.is_empty() {
				connected.users.remove(&self.user);
			}
		}
		self.presence.changed(self.user);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_leftover_connection_does_not_take_a_computer_offline() {
		let presence = Presence::default();
		let (user, device) = (Uuid::new_v4(), Uuid::new_v4());
		let (old, mut events) = presence.connect(user, device);
		assert_eq!(events.try_recv().unwrap(), Event::Changed);
		let (new, _events) = presence.connect(user, device);
		assert_eq!(events.try_recv().unwrap(), Event::Replaced);
		drop(old);
		assert!(presence.is_online(user, device));
		drop(new);
		assert!(!presence.is_online(user, device));
		assert!(presence.lock().users.is_empty());
	}

	#[test]
	fn other_accounts_hear_nothing() {
		let presence = Presence::default();
		let (_mine, mut mine) = presence.connect(Uuid::new_v4(), Uuid::new_v4());
		mine.try_recv().unwrap();
		let _other = presence.connect(Uuid::new_v4(), Uuid::new_v4());
		assert!(mine.try_recv().is_err());
	}
}
