//! Everything about the network, beside the user interface: requests to the API, being online, and sessions.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use uuid::Uuid;
use zestrel_brand::API_URL;
use zestrel_client::{Client, Error, Live, Result, SecretKey};
use zestrel_net::Network;
use zestrel_protocol::{Hosting, Route};
use zestrel_session::{Desk, Event, Guest, Host, Rules, Show, Visit};

#[cfg(target_os = "linux")]
use crate::{identity, permission::Permission};

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("the system can start threads")
});

static CLIENT: LazyLock<Client> = LazyLock::new(|| {
    // Only development builds can be pointed elsewhere, so nobody can redirect a password with a setting.
    let other = std::env::var("ZESTREL_API").ok().filter(|_| cfg!(debug_assertions));
    Client::new(other.unwrap_or_else(|| API_URL.to_owned()))
});

/// Runs a request to its end, even when nobody waits for the answer any more.
pub async fn request<T, F>(ask: impl FnOnce(&'static Client) -> F) -> Result<T>
where
    T: Send + 'static,
    F: Future<Output = Result<T>> + Send + 'static,
{
    RUNTIME.spawn(ask(&CLIENT)).await.unwrap_or_else(|error| {
        tracing::error!("a request crashed: {error}");
        Err(Error::Unreachable)
    })
}

/// Runs beside the user interface until it ends by itself.
#[cfg(windows)]
pub fn spawn(work: impl Future<Output = ()> + Send + 'static) {
    RUNTIME.spawn(work);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    Live(Live),
    /// Who is connected to this computer now.
    Guests(Vec<Guest>),
    /// Others can't control this computer, because of its system or its graphics card.
    CantHost,
    /// What the user of this computer said about showing the screen.
    #[cfg(target_os = "linux")]
    Permission(Permission),
}

/// This computer's way to others, and theirs to this one. It goes offline when the last clone is dropped.
#[derive(Clone)]
pub struct Line {
    token: String,
    network: watch::Receiver<Option<Network>>,
    may_host: Arc<watch::Sender<bool>>,
    rules: Arc<watch::Sender<Rules>>,
    dismissals: UnboundedSender<()>,
    #[cfg(target_os = "linux")]
    offer: Offer,
}

/// Goes online. `may_host` lets others control this computer, if it can do that.
pub fn go_online(token: String, key: SecretKey, may_host: bool, rules: Rules) -> (Line, UnboundedReceiver<News>) {
    let (news, received) = unbounded_channel();
    let (dismissals, dismissed) = unbounded_channel();
    let (opened, network) = watch::channel(None);
    let (may_host, allowed) = watch::channel(may_host);
    let (ruling, rules) = watch::channel(rules);
    let (offer, desk) = Offer::new(news.clone());
    let line = Line {
        rules: Arc::new(ruling),
        token: token.clone(),
        network,
        may_host: Arc::new(may_host),
        dismissals,
        #[cfg(target_os = "linux")]
        offer: offer.clone(),
    };
    RUNTIME.spawn(async move {
        offer.look();
        let network = match Network::open(key).await {
            Ok(network) => Some(network),
            Err(error) => {
                tracing::error!("no sessions are possible: {error:#}");
                None
            }
        };
        opened.send_replace(network.clone());
        let (hosting, report) = watch::channel(None);
        let (live, updates) = unbounded_channel();
        // Each one ends when the other does.
        tokio::join!(
            CLIENT.stay_online(&token, live, report),
            answer(
                network.clone(),
                hosting,
                updates,
                (allowed, rules, desk),
                dismissed,
                news
            ),
        );
        if let Some(network) = network {
            network.close().await;
        }
    });
    (line, received)
}

/// Passes on what the server says, and lets the computers in that it announces.
async fn answer(
    network: Option<Network>,
    hosting: watch::Sender<Option<Hosting>>,
    mut updates: UnboundedReceiver<Live>,
    (mut allowed, rules, desk): (watch::Receiver<bool>, watch::Receiver<Rules>, FoundDesk),
    mut dismissed: UnboundedReceiver<()>,
    news: UnboundedSender<News>,
) {
    let mut desk = Some(desk);
    let mut addresses = network.as_ref().map(Network::addresses);
    let mut host: Option<Host> = None;
    let mut guests: Option<watch::Receiver<Vec<Guest>>> = None;
    loop {
        let desk_here = desk.as_mut().and_then(|desk| desk.borrow_and_update().clone());
        let wanted = network.clone().zip(desk_here).filter(|_| *allowed.borrow_and_update());
        match (wanted, &host) {
            (Some((network, desk)), None) => {
                let new = Host::start(network, desk, rules.clone());
                guests = Some(new.guests());
                host = Some(new);
            }
            (None, Some(_)) => {
                (host, guests) = (None, None);
                let _ = news.send(News::Guests(Vec::new()));
            }
            _ => {}
        }
        let here = host.as_ref().map(|_| Hosting {
            addresses: addresses
                .as_mut()
                .map_or(Vec::new(), |found| found.borrow_and_update().clone()),
            visitors: guests.as_mut().map_or(Vec::new(), |guests| {
                guests.borrow_and_update().iter().map(|guest| guest.device).collect()
            }),
            knows_limits: true,
        });
        hosting.send_if_modified(|old| {
            let is_news = *old != here;
            *old = here;
            is_news
        });
        tokio::select! {
            update = updates.recv() => match update {
                None => return,
                Some(Live::Relay(pass)) => if let Some(network) = &network
                    && let Err(error) = network.use_relay(&pass).await
                {
                    tracing::warn!("the relay can't be used: {error:#}");
                },
                Some(Live::Visitor(visitor)) => if let Some(host) = &host {
                    host.expect(visitor);
                },
                Some(Live::Dismiss(device)) => if let Some(host) = &host {
                    host.dismiss(device);
                },
                Some(Live::Limit(device, control)) => if let Some(host) = &host {
                    host.limit(device, control);
                },
                // The main window may be gone while others still show computers.
                Some(update) => {
                    let _ = news.send(News::Live(update));
                }
            },
            () = changed(&mut guests) => {
                let list = guests.as_ref().map_or(Vec::new(), |guests| guests.borrow().clone());
                let _ = news.send(News::Guests(list));
            }
            () = changed(&mut addresses) => {}
            () = changed(&mut desk) => {}
            is_open = allowed.changed() => if is_open.is_err() {
                return;
            },
            Some(()) = dismissed.recv() => if let Some(host) = &host {
                host.dismiss_everyone();
            },
        }
    }
}

async fn changed<T>(watched: &mut Option<watch::Receiver<T>>) {
    if let Some(watched) = watched
        && watched.changed().await.is_ok()
    {
        return;
    }
    std::future::pending().await
}

type FoundDesk = watch::Receiver<Option<Arc<dyn Desk>>>;

/// Offers this computer's screen and input to others, once it's known that they can be shared.
#[derive(Clone)]
struct Offer {
    desk: Arc<watch::Sender<Option<Arc<dyn Desk>>>>,
    news: UnboundedSender<News>,
}

impl Offer {
    fn new(news: UnboundedSender<News>) -> (Self, FoundDesk) {
        let (desk, found) = watch::channel(None);
        let desk = Arc::new(desk);
        (Self { desk, news }, found)
    }

    #[cfg(windows)]
    fn look(self) {
        tokio::task::spawn_blocking(move || self.make(zestrel_session::ThisComputer::new()));
    }

    #[cfg(target_os = "linux")]
    fn look(self) {
        tokio::task::spawn_blocking(move || self.try_with(identity::permission()));
    }

    #[cfg(target_os = "macos")]
    fn look(self) {
        let _ = self.news.send(News::CantHost);
    }

    #[cfg(not(target_os = "macos"))]
    fn make(&self, computer: anyhow::Result<zestrel_session::ThisComputer>) {
        match computer {
            Ok(computer) => {
                let desk: Arc<dyn Desk> = Arc::new(computer);
                self.desk.send_replace(Some(desk));
            }
            #[cfg(target_os = "linux")]
            Err(error) if error.is::<zestrel_session::NeedsPermission>() => {
                let _ = self.news.send(News::Permission(Permission::Missing));
            }
            Err(error) => {
                tracing::warn!("this computer can't be controlled: {error:#}");
                let _ = self.news.send(News::CantHost);
            }
        }
    }

    /// The token changes with every session.
    #[cfg(target_os = "linux")]
    fn try_with(&self, token: Option<String>) {
        // The desk holds on to this, so it must not hold on to the desk.
        let (desk, news) = (Arc::downgrade(&self.desk), self.news.clone());
        let permission = zestrel_session::Permission::new(token, move |next| {
            identity::keep_permission(next);
            if next.is_none() {
                let _ = news.send(News::Permission(Permission::Missing));
                if let Some(desk) = desk.upgrade() {
                    desk.send_replace(None);
                }
            }
        });
        self.make(zestrel_session::ThisComputer::new(permission));
    }

    /// Opens the desktop's own window, and waits for the user.
    #[cfg(target_os = "linux")]
    fn ask(self) {
        let answer = match zestrel_session::ask_permission() {
            Ok(token) => {
                identity::keep_permission(Some(&token));
                self.try_with(Some(token));
                Permission::Given
            }
            Err(error) => {
                tracing::warn!("the screen can't be shown: {error:#}");
                Permission::Refused
            }
        };
        let _ = self.news.send(News::Permission(answer));
    }
}

impl Line {
    /// Lets the desktop ask the user whether others may see and use it. The answer comes as news.
    #[cfg(target_os = "linux")]
    pub fn ask_permission(&self) {
        let offer = self.offer.clone();
        RUNTIME.spawn_blocking(move || offer.ask());
    }

    pub fn allow(&self, may_host: bool) {
        self.may_host.send_replace(may_host);
    }

    /// How others are treated from now on.
    pub fn rule(&self, rules: Rules) {
        self.rules.send_replace(rules);
    }

    /// Ends the sessions of others with this computer.
    pub fn dismiss_everyone(&self) {
        let _ = self.dismissals.send(());
    }

    /// Asks the server for the way to another computer, which also announces this one there.
    pub async fn find(&self, device: Uuid) -> Result<Way> {
        let (token, mut network) = (self.token.clone(), self.network.clone());
        RUNTIME
            .spawn(async move {
                let opened = tokio::time::timeout(Duration::from_secs(10), network.wait_for(Option::is_some)).await;
                let network = opened.ok().and_then(|found| found.ok()?.clone());
                Ok(Way {
                    network: network.ok_or(Error::Unreachable)?,
                    route: CLIENT.start_session(&token, device).await?,
                })
            })
            .await
            .unwrap_or(Err(Error::Unreachable))
    }

    /// Tells everyone that this computer leaves.
    pub fn close(&self) -> impl Future<Output = ()> + use<> {
        let network = self.network.borrow().clone();
        let closing = RUNTIME.spawn(async move {
            if let Some(network) = network {
                network.close().await;
            }
        });
        async {
            let _ = closing.await;
        }
    }
}

/// How to reach another computer. Good for one session, within a minute.
pub struct Way {
    network: Network,
    route: Route,
}

impl Way {
    pub fn visit<S: Show>(
        self,
        events: UnboundedSender<Event>,
        open: impl FnOnce() -> anyhow::Result<S> + Send + 'static,
    ) -> Visit {
        let _runtime = RUNTIME.enter();
        Visit::start(self.network, self.route, events, open)
    }
}
