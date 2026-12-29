// Which computers are connected right now. Kept in memory, so there can only be one API process.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use uuid::Uuid;
use zestrel_protocol::{Hosting, Visitor};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
	/// Something about the account or its friends is no longer the same.
	Changed,
	/// The computer signed out or was removed.
	SignedOut,
	/// It connected again, so this connection is a leftover.
	Replaced,
	/// Another computer is about to start a session with it.
	Visitor(Visitor),
}

struct Connection {
	number: u64,
	events: UnboundedSender<Event>,
	/// Only while it accepts sessions.
	hosting: Option<Hosting>,
}

#[derive(Default)]
struct Connected {
	last_number: u64,
	users: HashMap<Uuid, HashMap<Uuid, Connection>>,
	/// Whose changes each connected account wants to hear about, and the same the other way around.
	watching: HashMap<Uuid, HashSet<Uuid>>,
	watchers: HashMap<Uuid, HashSet<Uuid>>,
}

impl Connected {
	fn watch(&mut self, user: Uuid, friends: HashSet<Uuid>) {
		for friend in self.watching.remove(&user).unwrap_or_default() {
			if let Some(watchers) = self.watchers.get_mut(&friend) {
				watchers.remove(&user);
				if watchers.is_empty() {
					self.watchers.remove(&friend);
				}
			}
		}
		if friends.is_empty() {
			return;
		}
		for friend in &friends {
			self.watchers.entry(*friend).or_default().insert(user);
		}
		self.watching.insert(user, friends);
	}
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
			let before = connected.users.entry(user).or_default().insert(
				device,
				Connection {
					number,
					events,
					hosting: None,
				},
			);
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

	pub fn accepts_sessions(&self, user: Uuid, device: Uuid) -> bool {
		self.hosting(user, device).is_some()
	}

	fn hosting(&self, user: Uuid, device: Uuid) -> Option<Hosting> {
		self.lock().users.get(&user)?.get(&device)?.hosting.clone()
	}

	/// Announces a visitor to a computer and returns where it can be reached, or `None` when it accepts no sessions.
	pub fn announce(&self, user: Uuid, device: Uuid, visitor: Visitor) -> Option<Vec<String>> {
		let connected = self.lock();
		let connection = connected.users.get(&user)?.get(&device)?;
		let hosting = connection.hosting.as_ref()?;
		connection.events.send(Event::Visitor(visitor)).ok()?;
		Some(hosting.addresses.clone())
	}

	/// Tells every connected computer of an account and of its friends to look again.
	pub fn changed(&self, user: Uuid) {
		let connected = self.lock();
		let watchers = connected.watchers.get(&user).into_iter().flatten();
		for account in watchers.chain([&user]) {
			for connection in connected.users.get(account).into_iter().flat_map(HashMap::values) {
				let _ = connection.events.send(Event::Changed);
			}
		}
	}

	/// Lets a connected account hear about its friends' changes, until it disconnects or this is called again.
	pub fn watch(&self, user: Uuid, friends: HashSet<Uuid>) {
		let mut connected = self.lock();
		if connected.users.contains_key(&user) {
			connected.watch(user, friends);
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

impl Online {
	/// Remembers whether this computer accepts sessions.
	pub fn set_hosting(&self, hosting: Option<Hosting>) {
		let is_news = {
			let mut connected = self.presence.lock();
			let connection = connected
				.users
				.get_mut(&self.user)
				.and_then(|devices| devices.get_mut(&self.device))
				.filter(|connection| connection.number == self.number);
			let Some(connection) = connection else { return };
			let is_news = connection.hosting.is_some() != hosting.is_some();
			connection.hosting = hosting;
			is_news
		};
		if is_news {
			self.presence.changed(self.user);
		}
	}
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
				connected.watch(self.user, HashSet::new());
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
	fn friends_hear_until_they_leave() {
		let presence = Presence::default();
		let (ada, bob) = (Uuid::new_v4(), Uuid::new_v4());
		// Accounts that aren't connected are not remembered.
		presence.watch(ada, HashSet::from([bob]));
		assert!(presence.lock().watchers.is_empty());

		let (mine, mut events) = presence.connect(ada, Uuid::new_v4());
		events.try_recv().unwrap();
		presence.watch(ada, HashSet::from([bob]));
		let theirs = presence.connect(bob, Uuid::new_v4());
		assert_eq!(events.try_recv().unwrap(), Event::Changed);
		drop(theirs);
		assert_eq!(events.try_recv().unwrap(), Event::Changed);
		presence.watch(ada, HashSet::new());
		presence.changed(bob);
		assert!(events.try_recv().is_err());

		presence.watch(ada, HashSet::from([bob]));
		drop(mine);
		let connected = presence.lock();
		assert!(connected.watchers.is_empty() && connected.watching.is_empty());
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
