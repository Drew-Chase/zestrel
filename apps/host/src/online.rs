use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::{mpsc, watch};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use zestrel_client::{Live, SecretKey};
use zestrel_net::Network;
use zestrel_protocol::Hosting;
use zestrel_session::{Guest, Host, Rules, ThisComputer};
use zestrel_system::{Attention, Kept};

use crate::{app, setup, sign};

/// Goodbyes need a moment to leave.
const CLOSING_LIMIT: Duration = Duration::from_secs(2);

/// Hosts until this computer signed out. The service starts it again after an error.
pub fn run() -> Result<()> {
    let kept = zestrel_system::read()?;
    // Otherwise Windows says that monitors are smaller than they are.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let mut computer = ThisComputer::new().context("this computer can't be controlled")?;
    match Attention::open() {
        Ok(attention) => computer = computer.with_attention(move || attention.ask()),
        Err(error) => tracing::warn!("Ctrl+Alt+Del doesn't work: {error:#}"),
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    runtime.block_on(stay(kept, computer))
}

async fn stay(kept: Kept, computer: ThisComputer) -> Result<()> {
    let network = Network::open(SecretKey::from_bytes(&kept.key)).await?;
    // The settings belong to programs of the user, and those can't tell this one what to do.
    let (_ruling, rules) = watch::channel(Rules::default());
    let host = Arc::new(Host::start(network.clone(), Arc::new(computer), rules));
    tokio::spawn(app::talk(host.clone()));
    sign::watch(host.clone())?;

    let mut addresses = network.addresses();
    let mut guests = host.guests();
    let first = describe(&mut addresses, &mut guests);
    let (hosting, report) = watch::channel(Some(first));
    let (sender, mut live) = mpsc::unbounded_channel();
    let token = kept.session.token.clone();
    tokio::spawn(async move { setup::client().stay_online_as_host(&token, sender, report).await });
    tracing::info!("hosting for {}", kept.session.device);
    loop {
        tokio::select! {
            news = live.recv() => match news {
                Some(Live::Relay(pass)) => if let Err(error) = network.use_relay(&pass).await {
                    tracing::warn!("the relay can't be used: {error:#}");
                },
                // The server only sends computers of the same account here. This makes sure of it.
                Some(Live::Visitor(visitor)) if visitor.owner == kept.session.account.email => host.expect(visitor),
                Some(Live::Visitor(_)) => tracing::warn!("a computer of another account was announced"),
                Some(Live::Dismiss(device)) => host.dismiss(device),
                Some(Live::Limit(device, control)) => host.limit(device, control),
                Some(Live::SignedOut) => {
                    tracing::info!("turned off");
                    host.dismiss_everyone();
                    forget(&kept);
                    break;
                }
                Some(Live::Overview(_) | Live::Disconnected) => {}
                None => anyhow::bail!("the connection to the server ended"),
            },
            Ok(()) = addresses.changed() => {
                hosting.send_replace(Some(describe(&mut addresses, &mut guests)));
            }
            Ok(()) = guests.changed() => {
                hosting.send_replace(Some(describe(&mut addresses, &mut guests)));
            }
        }
    }
    let _ = tokio::time::timeout(CLOSING_LIMIT, network.close()).await;
    Ok(())
}

fn describe(addresses: &mut watch::Receiver<Vec<String>>, guests: &mut watch::Receiver<Vec<Guest>>) -> Hosting {
    Hosting {
        addresses: addresses.borrow_and_update().clone(),
        visitors: guests.borrow_and_update().iter().map(|guest| guest.device).collect(),
        knows_limits: true,
    }
}

/// Unless an admin already set up another host here, which made the server sign this one out.
fn forget(kept: &Kept) {
    if zestrel_system::read().is_ok_and(|now| now.key == kept.key) {
        zestrel_system::forget();
    }
}
