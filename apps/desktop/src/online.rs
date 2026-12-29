//! Runs requests to the API beside the user interface.

use std::sync::LazyLock;

use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use zestrel_brand::API_URL;
use zestrel_client::{Client, Error, Live, Result};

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

/// Keeps this computer online until the receiver is dropped.
pub fn stay_online(token: String) -> UnboundedReceiver<Live> {
    let (sender, receiver) = unbounded_channel();
    RUNTIME.spawn(async move {
        CLIENT
            .stay_online(&token, sender, tokio::sync::watch::channel(None).1)
            .await
    });
    receiver
}
