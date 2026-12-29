use std::collections::HashMap;
use std::net::TcpListener;

use iroh_base::{RelayUrl, SecretKey};
use iroh_relay::client::ClientBuilder;
use iroh_relay::tls::{CaTlsConfig, default_provider};
use zestrel_hosting::RelayPasses;

use crate::settings::Settings;
use crate::start;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn load(values: &[(&str, &str)], debug: bool) -> anyhow::Result<Settings> {
    let values: HashMap<_, _> = values.iter().copied().collect();
    Settings::load(|name| values.get(name).map(|value| value.to_string()), debug)
}

#[test]
fn release_needs_a_long_token() {
    assert!(load(&[], true).is_ok());
    assert!(load(&[], false).is_err());
    assert!(load(&[("RELAY_ACCESS_TOKEN", "short")], false).is_err());
    let settings = load(&[("RELAY_ACCESS_TOKEN", TOKEN)], false).unwrap();
    assert_eq!(settings.address.to_string(), "127.0.0.1:8091");
}

#[test]
fn bad_settings_are_refused() {
    assert_eq!(load(&[("RELAY_PORT", "9000")], true).unwrap().address.port(), 9000);
    for (name, value) in [
        ("RELAY_PORT", "0"),
        ("RELAY_PORT", "http"),
        ("BIND_ADDRESS", "everywhere"),
        ("RELAY_URL", "nonsense"),
        ("RELAY_CLIENT_MEGABITS", "0"),
        ("RELAY_CLIENT_MEGABITS", "4000000000"),
    ] {
        assert!(load(&[(name, value)], true).is_err(), "{name}={value} was accepted");
    }
}

#[tokio::test]
async fn only_computers_with_a_pass_get_in() {
    let port = TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();
    // Apps sign the address they connect to, so it must match the relay's own.
    let address = format!("http://127.0.0.1:{port}");
    let settings = [
        ("RELAY_ACCESS_TOKEN", TOKEN),
        ("RELAY_PORT", &port),
        ("RELAY_URL", &address),
    ];
    let relay = start(load(&settings, true).unwrap()).await.unwrap();
    let url: RelayUrl = address.parse().unwrap();
    let tls = CaTlsConfig::default().client_config(default_provider()).unwrap();
    let passes = RelayPasses::new(Some(TOKEN.to_owned()), false).unwrap();
    let (key, other) = (SecretKey::generate(), SecretKey::generate());
    let (own, others) = (
        passes.issue(key.public().as_bytes()),
        passes.issue(other.public().as_bytes()),
    );
    for (token, admitted) in [
        (Some(own.as_str()), true),
        (Some(&others), false),
        (Some(TOKEN), false),
        (None, false),
    ] {
        let mut client =
            ClientBuilder::new(url.clone(), key.clone(), Default::default()).tls_client_config(tls.clone());
        if let Some(token) = token {
            client = client.auth_token(token);
        }
        let connected = client.connect().await;
        assert_eq!(connected.is_ok(), admitted, "token {token:?}: {:?}", connected.err());
    }
    relay.shutdown().await.unwrap();
}
