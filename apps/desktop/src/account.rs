//! Who is signed in, and the live overview of their computers and friends.

use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AppContext, Context, Entity, SharedString, Subscription, Task, Window};
use uuid::Uuid;
use zestrel_client::{Error, Live, Result};
use zestrel_protocol::{Device, Overview, Session};
use zestrel_session::Guest;

use crate::identity::Identity;
use crate::online::{Line, News, go_online, request};
use crate::security::SecurityCard;
use crate::shell::{Page, Shell};
use crate::sign_in::{SignIn, SignedIn};

pub enum Account {
    /// Reading the keychain.
    Opening,
    SignedOut {
        form: Entity<SignIn>,
        _signed_in: Subscription,
    },
    SignedIn(Box<Online>),
}

pub struct Online {
    pub session: Session,
    /// Unknown until the first connection.
    pub overview: Option<Overview>,
    pub is_connected: bool,
    pub renaming: Option<Renaming>,
    /// The address of the friend to invite.
    pub invited: Entity<InputState>,
    pub security: Entity<SecurityCard>,
    /// The computer or friend whose removal needs a second click.
    pub removing: Option<Uuid>,
    pub problem: Option<SharedString>,
    pub is_leaving: bool,
    pub line: Line,
    /// Who is connected to this computer.
    pub guests: Vec<Guest>,
    _updates: Task<()>,
    _clock: Task<()>,
    _enter: Subscription,
}

pub struct Renaming {
    pub device: Uuid,
    pub name: Entity<InputState>,
    _enter: Subscription,
}

impl Shell {
    /// Reads the keychain, which may take a while, and continues where the user left off.
    pub(crate) fn open_account(window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let (identity, session) = cx.background_spawn(async { Identity::open() }).await;
            this.update_in(cx, |shell, window, cx| {
                shell.identity = Some(identity);
                match session {
                    Some(session) => shell.enter(session, window, cx),
                    None => shell.ask_to_sign_in(None, window, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn ask_to_sign_in(&mut self, problem: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let form = cx.new(|cx| SignIn::new(identity, problem, window, cx));
        let _signed_in = cx.subscribe_in(&form, window, |shell, _, SignedIn(session), window, cx| {
            shell.enter(session.clone(), window, cx);
        });
        self.close_sessions(cx);
        self.account = Account::SignedOut { form, _signed_in };
        #[cfg(windows)]
        {
            // Nobody can connect now, and only the user can change that.
            crate::background::start_with_system(false);
            crate::background::show(window);
        }
        self.indicate(cx);
        self.page = Page::Computers;
        cx.notify();
    }

    fn enter(&mut self, session: Session, window: &mut Window, cx: &mut Context<Self>) {
        let Some(identity) = &self.identity else {
            return;
        };
        let key = identity.computer.key.clone();
        let (line, mut updates) = go_online(session.token.clone(), key, self.settings.may_be_controlled);
        let _updates = cx.spawn_in(window, async move |this, cx| {
            while let Some(update) = updates.recv().await {
                let result = this.update_in(cx, |shell, window, cx| shell.follow(update, window, cx));
                if result.is_err() {
                    return;
                }
            }
        });
        // "5 minutes ago" has to become "6 minutes ago".
        let _clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(60)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        let invited = cx.new(|cx| InputState::new(window, cx).placeholder("friend@example.com"));
        let _enter = cx.subscribe_in(&invited, window, |shell, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                shell.invite(window, cx);
            }
        });
        #[cfg(windows)]
        crate::background::start_with_system(self.settings.starts_with_system);
        let security = cx.new(|cx| SecurityCard::new(session.token.clone(), window, cx));
        self.account = Account::SignedIn(Box::new(Online {
            session,
            overview: None,
            invited,
            security,
            is_connected: false,
            renaming: None,
            removing: None,
            problem: None,
            is_leaving: false,
            line,
            guests: Vec::new(),
            _updates,
            _clock,
            _enter,
        }));
        cx.notify();
    }

    fn follow(&mut self, update: News, window: &mut Window, cx: &mut Context<Self>) {
        let Some(online) = self.online_mut() else {
            return;
        };
        match update {
            News::Live(Live::Overview(mut overview)) => {
                sort(&mut overview.devices, online.session.device);
                let is_listed = |id: Uuid| {
                    overview.devices.iter().any(|device| device.id == id)
                        || overview.friends.iter().any(|friend| friend.id == id)
                };
                online.renaming.take_if(|renaming| !is_listed(renaming.device));
                online.removing.take_if(|id| !is_listed(*id));
                online.overview = Some(overview);
                online.is_connected = true;
            }
            News::Live(Live::Disconnected) => online.is_connected = false,
            News::Live(Live::SignedOut) => self.was_signed_out(window, cx),
            // Handled beside the user interface.
            News::Live(Live::Relay(_) | Live::Visitor(_) | Live::Dismiss(_)) => {}
            News::Guests(guests) => {
                online.guests = guests;
                self.indicate(cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn online(&self) -> Option<&Online> {
        match &self.account {
            Account::SignedIn(online) => Some(online),
            _ => None,
        }
    }

    fn online_mut(&mut self) -> Option<&mut Online> {
        match &mut self.account {
            Account::SignedIn(online) => Some(online),
            _ => None,
        }
    }

    /// The server no longer accepts this computer: it was removed, or the password was reset.
    fn was_signed_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // While leaving, the server signs this computer out because we asked.
        if self.online().is_none_or(|online| online.is_leaving) {
            return;
        }
        self.leave(
            "This computer was signed out. Sign in to use it again.",
            false,
            window,
            cx,
        );
    }

    pub(crate) fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave("", true, window, cx);
    }

    /// Forgets the sign-in before showing the form, so a new sign-in can't be the one that gets forgotten.
    fn leave(&mut self, reason: &'static str, tell_server: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let Some(online) = self.online_mut().filter(|online| !online.is_leaving) else {
            return;
        };
        online.is_leaving = true;
        let token = online.session.token.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_spawn(async move { identity.keep(None) }).await;
            let mut reason = reason;
            if tell_server {
                let logout = request(move |client| async move { client.logout(&token).await });
                if !matches!(logout.await, Ok(()) | Err(Error::SignedOut)) {
                    reason = "You're signed out here. Zestrel couldn't be reached, so this computer stays on your \
                              list until you remove it.";
                }
            }
            this.update_in(cx, |shell, window, cx| {
                let reason = (!reason.is_empty()).then(|| reason.into());
                shell.ask_to_sign_in(reason, window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn start_renaming(&mut self, device: &Device, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(device.name.clone()));
        let _enter = cx.subscribe_in(&name, window, |shell, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                shell.rename(window, cx);
            }
        });
        name.update(cx, |name, cx| name.focus(window, cx));
        let device = device.id;
        if let Some(online) = self.online_mut() {
            online.problem = None;
            online.removing = None;
            online.renaming = Some(Renaming { device, name, _enter });
        }
        cx.notify();
    }

    pub(crate) fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(online) = self.online_mut() else {
            return;
        };
        let Some(renaming) = online.renaming.take() else {
            return;
        };
        let token = online.session.token.clone();
        let name = renaming.name.read(cx).value().trim().to_owned();
        let device = renaming.device;
        let work = request(move |client| async move { client.rename(&token, device, &name).await });
        self.change(work, window, cx);
    }

    pub(crate) fn ask_to_remove(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(online) = self.online_mut() {
            online.problem = None;
            online.renaming = None;
            online.removing = Some(id);
        }
        cx.notify();
    }

    pub(crate) fn remove(&mut self, device: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(online) = self.online_mut() else {
            return;
        };
        online.removing = None;
        let token = online.session.token.clone();
        let work = request(move |client| async move { client.remove(&token, device).await });
        self.change(work, window, cx);
    }

    pub(crate) fn invite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(online) = self.online() else {
            return;
        };
        let field = online.invited.clone();
        let token = online.session.token.clone();
        let email = field.read(cx).value().trim().to_owned();
        let invite = request(move |client| async move { client.invite(&token, &email).await });
        let work = cx.spawn_in(window, async move |_, cx| {
            let result = invite.await;
            if result.is_ok() {
                field
                    .update_in(cx, |field, window, cx| field.set_value("", window, cx))
                    .ok();
            }
            result
        });
        self.change(work, window, cx);
    }

    pub(crate) fn accept(&mut self, invitation: Uuid, window: &Window, cx: &mut Context<Self>) {
        let Some(token) = self.token() else { return };
        let work = request(move |client| async move { client.accept(&token, invitation).await });
        self.change(work, window, cx);
    }

    /// Declines a received invitation, or takes back a sent one.
    pub(crate) fn dismiss(&mut self, invitation: Uuid, window: &Window, cx: &mut Context<Self>) {
        let Some(token) = self.token() else { return };
        let work = request(move |client| async move { client.dismiss(&token, invitation).await });
        self.change(work, window, cx);
    }

    pub(crate) fn unfriend(&mut self, friend: Uuid, window: &Window, cx: &mut Context<Self>) {
        let Some(token) = self.token() else { return };
        self.keep_as_is(cx);
        let work = request(move |client| async move { client.unfriend(&token, friend).await });
        self.change(work, window, cx);
    }

    pub(crate) fn share(
        &mut self,
        device: Uuid,
        friend: Uuid,
        is_shared: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(token) = self.token() else { return };
        let work = request(move |client| async move { client.share(&token, device, friend, is_shared).await });
        self.change(work, window, cx);
    }

    /// A message belongs to the page it appeared on.
    pub(crate) fn forget_problem(&mut self) {
        if let Some(online) = self.online_mut() {
            online.problem = None;
        }
    }

    fn token(&self) -> Option<String> {
        Some(self.online()?.session.token.clone())
    }

    pub(crate) fn keep_as_is(&mut self, cx: &mut Context<Self>) {
        if let Some(online) = self.online_mut() {
            online.renaming = None;
            online.removing = None;
        }
        cx.notify();
    }

    /// The new overview arrives through the live connection, so only problems need handling here.
    fn change(&mut self, work: impl Future<Output = Result<()>> + 'static, window: &Window, cx: &mut Context<Self>) {
        if let Some(online) = self.online_mut() {
            online.problem = None;
        }
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let Err(error) = work.await else {
                return;
            };
            this.update_in(cx, |shell, window, cx| {
                if error == Error::SignedOut {
                    shell.was_signed_out(window, cx);
                } else if let Some(online) = shell.online_mut() {
                    online.problem = Some(error.to_string().into());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// This computer first, then the ones that can be reached, each by name.
fn sort(devices: &mut [Device], this_computer: Uuid) {
    devices.sort_by_cached_key(|device| {
        (
            device.id != this_computer,
            !device.online,
            device.name.to_lowercase(),
            device.id,
        )
    });
}

pub fn last_seen(seconds_ago: i64) -> String {
    format!("Last seen {}", ago(seconds_ago))
}

pub fn ago(seconds: i64) -> String {
    let (amount, unit) = match seconds {
        ..60 => return "just now".to_owned(),
        60..3600 => (seconds / 60, "minute"),
        3600..86400 => (seconds / 3600, "hour"),
        _ => (seconds / 86400, "day"),
    };
    let plural = if amount == 1 { "" } else { "s" };
    format!("{amount} {unit}{plural} ago")
}

#[cfg(test)]
mod tests {
    use zestrel_protocol::System;

    use super::*;

    #[test]
    fn this_computer_comes_first_then_the_reachable_ones() {
        let device = |id: u128, name: &str, online| Device {
            id: Uuid::from_u128(id),
            name: name.to_owned(),
            system: System::Linux,
            shared_with: Vec::new(),
            key: String::new(),
            online,
            address: None,
            last_seen: 0,
            accepts_sessions: false,
        };
        let mut devices = [
            device(1, "Attic", false),
            device(2, "studio", true),
            device(3, "Den", true),
            device(4, "Zoo", true),
        ];
        sort(&mut devices, Uuid::from_u128(4));
        assert_eq!(devices.map(|device| device.name), ["Zoo", "Den", "studio", "Attic"]);
    }

    #[test]
    fn times_read_naturally() {
        // Clocks differ, so the server's time may be ahead.
        assert_eq!(last_seen(-30), "Last seen just now");
        assert_eq!(last_seen(60), "Last seen 1 minute ago");
        assert_eq!(last_seen(7200), "Last seen 2 hours ago");
        assert_eq!(last_seen(90_000), "Last seen 1 day ago");
    }
}
