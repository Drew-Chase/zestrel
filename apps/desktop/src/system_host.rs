//! The part of this computer that also shows the login screen and admin prompts. It's a program of its own with every
//! right, off until an admin allows it. The app turns it on and off, and shows who is connected through it.

use gpui_kit::{AppContext, Context, SharedString};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use uuid::Uuid;
use zestrel_client::Error;
use zestrel_protocol::Control;
use zestrel_session::Guest;
use zestrel_system::{Answer, FromApp, FromHost, find_host};

use crate::online::{request, spawn};
use crate::shell::Shell;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Off,
    Changing,
    On,
}

pub struct SystemHost {
    pub access: Access,
    /// Who is connected through it. Its account can be another one than the app's.
    pub guests: Vec<Guest>,
    shows: watch::Sender<bool>,
    dismissals: UnboundedSender<()>,
}

impl SystemHost {
    pub fn follow(cx: &mut Context<Shell>) -> Self {
        let (news, mut received) = unbounded_channel();
        let (dismissals, dismissed) = unbounded_channel();
        let (shows, shown) = watch::channel(false);
        spawn(talk(news, shown, dismissed));
        cx.spawn(async move |this, cx| {
            while let Some(names) = received.recv().await {
                let result = this.update(cx, |shell, cx| {
                    let owner = shell
                        .online()
                        .filter(|online| zestrel_system::linked_device() == Some(online.session.device))
                        .map(|online| online.session.account.email.clone())
                        .unwrap_or_else(|| "Allowed by an admin of this computer".to_owned());
                    shell.system_host.guests = names
                        .into_iter()
                        .map(|name| Guest {
                            device: Uuid::nil(),
                            name,
                            owner: owner.clone(),
                            control: Control::ALL,
                        })
                        .collect();
                    shell.indicate(cx);
                    cx.notify();
                });
                if result.is_err() {
                    return;
                }
            }
        })
        .detach();
        Self {
            access: Access::Off,
            guests: Vec::new(),
            shows,
            dismissals,
        }
    }

    /// Tells the host whether the user sees that somebody is connected. If not, it shows that itself.
    pub fn shows(&self, is_shown: bool) {
        self.shows.send_replace(is_shown);
    }

    pub fn dismiss_everyone(&self) {
        let _ = self.dismissals.send(());
    }
}

/// Listens to the host for as long as the app runs. There may be none, or a new one.
async fn talk(
    news: UnboundedSender<Vec<String>>,
    mut shown: watch::Receiver<bool>,
    mut dismissed: UnboundedReceiver<()>,
) {
    loop {
        let result = talk_once(&news, &mut shown, &mut dismissed).await;
        if let Err(error) = result {
            tracing::debug!("the system host is gone: {error:#}");
        }
        if news.send(Vec::new()).is_err() {
            return;
        }
    }
}

async fn talk_once(
    news: &UnboundedSender<Vec<String>>,
    shown: &mut watch::Receiver<bool>,
    dismissed: &mut UnboundedReceiver<()>,
) -> anyhow::Result<()> {
    let (mut listener, mut speaker) = find_host().await?.split();
    // Meant for guests who are gone.
    while dismissed.try_recv().is_ok() {}
    let speak = async {
        shown.mark_changed();
        loop {
            let message = tokio::select! {
                changed = shown.changed() => {
                    changed?;
                    FromApp::Shows { is_shown: *shown.borrow_and_update() }
                }
                Some(()) = dismissed.recv() => FromApp::Dismiss,
            };
            speaker.say(&message).await?;
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };
    // Reading a line must not be interrupted, so it doesn't share a loop with the above.
    let listen = async {
        loop {
            if let FromHost::Guests { names } = listener.hear().await? {
                news.send(names)?;
            }
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };
    tokio::select! {
        result = speak => result,
        result = listen => result,
    }
}

impl Shell {
    /// Only a copy that the service looks after can have a system host. Development builds start it by hand.
    pub(crate) fn may_have_system_host(&self) -> bool {
        cfg!(debug_assertions) || matches!(self.updater, Some((_, zestrel_update::Installation::Managed)))
    }

    /// Another user of this computer may have changed it.
    pub(crate) fn look_for_system_host(&mut self) {
        if self.system_host.access != Access::Changing {
            let device = self.online().map(|online| online.session.device);
            self.system_host.access = match zestrel_system::linked_device() {
                Some(linked) if Some(linked) == device => Access::On,
                _ => Access::Off,
            };
        }
    }

    pub(crate) fn switch_system_host(&mut self, cx: &mut Context<Self>) {
        match self.system_host.access {
            Access::Off => self.turn_system_host_on(cx),
            Access::On => self.turn_system_host_off(cx),
            Access::Changing => {}
        }
    }

    fn turn_system_host_on(&mut self, cx: &mut Context<Self>) {
        let Some(token) = self.start_changing() else { return };
        cx.spawn(async move |this, cx| {
            let ticket = request(move |client| async move { client.host_ticket(&token).await }).await;
            let result = match ticket {
                // Windows asks for an admin now, which may take a while.
                Ok(ticket) => cx
                    .background_spawn(async move { zestrel_system::turn_on(&ticket) })
                    .await
                    .map_err(|error| {
                        tracing::error!("the system host wasn't turned on: {error:#}");
                        "That didn't work. Try again in a moment.".into()
                    }),
                Err(error) => Err(error.to_string().into()),
            };
            this.update(cx, |shell, cx| {
                let problem = match result {
                    Ok(Answer::Done) => None,
                    Ok(Answer::Refused) => Some("Nothing changed, because an admin has to allow this.".into()),
                    Err(problem) => Some(problem),
                };
                shell.system_host.access = Access::Off;
                shell.look_for_system_host();
                // The user may have changed their mind about others while Windows asked.
                if shell.system_host.access == Access::On && !shell.settings.may_be_controlled {
                    shell.turn_system_host_off(cx);
                }
                shell.explain(problem, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Needs no admin: whoever sits here may always make this computer safer.
    pub(crate) fn turn_system_host_off(&mut self, cx: &mut Context<Self>) {
        if self.system_host.access != Access::On {
            return;
        }
        let Some(token) = self.start_changing() else { return };
        // Even when the server can't be reached.
        self.system_host.dismiss_everyone();
        cx.spawn(async move |this, cx| {
            let result = request(move |client| async move { client.remove_host(&token).await }).await;
            this.update(cx, |shell, cx| {
                let problem = match result {
                    Ok(()) | Err(Error::SignedOut) => {
                        // The host forgets itself a moment later.
                        shell.system_host.access = Access::Off;
                        None
                    }
                    Err(error) => {
                        shell.system_host.access = Access::On;
                        Some(format!("The login screen and admin prompts can still be reached. {error}").into())
                    }
                };
                shell.explain(problem, cx);
            })
            .ok();
        })
        .detach();
    }

    fn start_changing(&mut self) -> Option<String> {
        let token = self.online()?.session.token.clone();
        self.system_host.access = Access::Changing;
        Some(token)
    }

    fn explain(&mut self, problem: Option<SharedString>, cx: &mut Context<Self>) {
        if let Some(online) = self.online_mut() {
            online.problem = problem;
        }
        cx.notify();
    }
}
