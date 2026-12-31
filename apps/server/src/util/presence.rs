// Which computers are connected right now. Kept in memory, so there can only be one API process.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use uuid::Uuid;
use zestrel_protocol::{Control, Hosting, Visitor};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
	/// Something about the account or its friends is no longer the same.
	Changed,
	/// The computer signed out or was removed.
	SignedOut,
	/// The computer got another system host, or has none any more.
	HostChanged,
	/// It connected again, so this connection is a leftover.
	Replaced,
	/// Another computer is about to start a session with it.
	Visitor(Visitor),
}

/// A computer connects with its app, and perhaps with its system host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
	App,
	SystemHost,
}

impl Part {
	/// The better host first.
	const ALL: [Self; 2] = [Self::SystemHost, Self::App];
}

/// Why a computer can't be visited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
	NotHosting,
	/// Someone else is there.
	Busy,
	/// It wouldn't keep the visitor from using what it may not.
	Outdated,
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
	users: HashMap<Uuid, HashMap<(Uuid, Part), Connection>>,
	/// Whose changes each connected account wants to hear about, and the same the other way around.
	watching: HashMap<Uuid, HashSet<Uuid>>,
	watchers: HashMap<Uuid, HashSet<Uuid>>,
}

impl Connected {
	/// The parts of a computer that accept sessions, the better one first.
	fn hosts(&self, user: Uuid, device: Uuid) -> impl Iterator<Item = (Part, &Connection, &Hosting)> {
		let devices = self.users.get(&user);
		Part::ALL.into_iter().filter_map(move |part| {
			let connection = devices?.get(&(device, part))?;
			Some((part, connection, connection.hosting.as_ref()?))
		})
	}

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
	pub fn connect(&self, user: Uuid, device: Uuid, part: Part) -> (Online, UnboundedReceiver<Event>) {
		let (events, receiver) = unbounded_channel();
		let number = {
			let mut connected = self.lock();
			connected.last_number += 1;
			let number = connected.last_number;
			let before = connected.users.entry(user).or_default().insert(
				(device, part),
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
			place: (device, part),
			number,
		};
		(online, receiver)
	}

	pub fn is_online(&self, user: Uuid, device: Uuid) -> bool {
		self.lock()
			.users
			.get(&user)
			.is_some_and(|devices| Part::ALL.iter().any(|part| devices.contains_key(&(device, *part))))
	}

	pub fn accepts_sessions(&self, user: Uuid, device: Uuid) -> bool {
		self.lock().hosts(user, device).next().is_some()
	}

	/// Announces a visitor to a computer and returns which part expects it, and where. Only computers of the same account
	/// may meet the system host, because it can do anything on the computer.
	pub fn announce(
		&self,
		user: Uuid,
		device: Uuid,
		visitor: Visitor,
		is_own: bool,
	) -> Result<(Part, Vec<String>), Refusal> {
		let connected = self.lock();
		let mut chosen = None;
		for (part, connection, hosting) in connected.hosts(user, device) {
			// The two don't know of each other's visitors.
			let is_chosen = chosen.is_none() && (is_own || part == Part::App);
			if !is_chosen && hosting.visitors.iter().any(|other| *other != visitor.device) {
				return Err(Refusal::Busy);
			}
			if is_chosen {
				chosen = Some((part, connection, hosting));
			}
		}
		let (part, connection, hosting) = chosen.ok_or(Refusal::NotHosting)?;
		if visitor.control != Control::ALL && !hosting.knows_limits {
			return Err(Refusal::Outdated);
		}
		let announced = connection.events.send(Event::Visitor(visitor));
		announced.map_err(|_| Refusal::NotHosting)?;
		Ok((part, hosting.addresses.clone()))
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
		self.tell(user, (device, Part::App), Event::SignedOut);
		self.host_changed(user, device);
	}

	/// The system host looks again whether it still is one.
	pub fn host_changed(&self, user: Uuid, device: Uuid) {
		self.tell(user, (device, Part::SystemHost), Event::HostChanged);
		self.changed(user);
	}

	fn tell(&self, user: Uuid, place: (Uuid, Part), event: Event) {
		if let Some(connection) = self.lock().users.get(&user).and_then(|devices| devices.get(&place)) {
			let _ = connection.events.send(event);
		}
	}

	fn lock(&self) -> MutexGuard<'_, Connected> {
		self.0.lock().unwrap_or_else(|e| e.into_inner())
	}
}

pub struct Online {
	presence: Presence,
	user: Uuid,
	place: (Uuid, Part),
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
				.and_then(|devices| devices.get_mut(&self.place))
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
				.get(&self.place)
				.is_none_or(|connection| connection.number != self.number)
			{
				return;
			}
			devices.remove(&self.place);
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
		let (old, mut events) = presence.connect(user, device, Part::App);
		assert_eq!(events.try_recv().unwrap(), Event::Changed);
		let (new, _events) = presence.connect(user, device, Part::App);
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

		let (mine, mut events) = presence.connect(ada, Uuid::new_v4(), Part::App);
		events.try_recv().unwrap();
		presence.watch(ada, HashSet::from([bob]));
		let theirs = presence.connect(bob, Uuid::new_v4(), Part::App);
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
		let (_mine, mut mine) = presence.connect(Uuid::new_v4(), Uuid::new_v4(), Part::App);
		mine.try_recv().unwrap();
		let _other = presence.connect(Uuid::new_v4(), Uuid::new_v4(), Part::App);
		assert!(mine.try_recv().is_err());
	}
}
