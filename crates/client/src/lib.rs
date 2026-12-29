//! Talks to the API. Needs a Tokio runtime.

mod live;

use std::time::Duration;

use data_encoding::HEXLOWER;
pub use iroh_base::SecretKey;
use reqwest::{Method, RequestBuilder, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;
use zestrel_protocol::{
    Challenge, CodeSent, DeviceProof, Failure, Forgot, Invite, Login, Register, Rename, Reset, Session, System, Verify,
    proof_message,
};

pub use live::Live;

const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The server said no, in words for the user.
    #[error("{0}")]
    Refused(String),
    /// The token doesn't work any more.
    #[error("Please sign in again.")]
    SignedOut,
    #[error("Can't reach Zestrel. Check your internet connection.")]
    Unreachable,
}

pub type Result<T> = std::result::Result<T, Error>;

/// Who this computer is.
#[derive(Clone)]
pub struct Computer {
    pub name: String,
    pub key: SecretKey,
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    server: String,
}

impl Client {
    /// `server` is an address such as `https://api.zestrel.app`.
    pub fn new(server: impl Into<String>) -> Self {
        // Fails when there already is one, which is just as good.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("the settings are valid");
        let server = server.into().trim_end_matches('/').to_owned();
        Self { http, server }
    }

    /// Asks for a code by email. [`Self::verify`] then creates the account.
    pub async fn register(&self, email: &str, password: &str) -> Result<Uuid> {
        let body = Register {
            email: email.to_owned(),
            password: password.to_owned(),
        };
        let sent: CodeSent = self.post("auth/register", &body).await?;
        Ok(sent.id)
    }

    pub async fn verify(&self, id: Uuid, code: &str, email: &str, computer: &Computer) -> Result<Session> {
        let body = Verify {
            id,
            code: code.to_owned(),
            device: self.prove(email, computer).await?,
        };
        self.post("auth/verify", &body).await
    }

    pub async fn login(&self, email: &str, password: &str, computer: &Computer) -> Result<Session> {
        let body = Login {
            email: email.to_owned(),
            password: password.to_owned(),
            device: self.prove(email, computer).await?,
        };
        // Here 401 means a wrong password, not a token that stopped working.
        let request = self.http.post(self.url("auth/login")).json(&body);
        read(send(request).await?).await
    }

    /// Asks for a code by email. [`Self::reset`] then changes the password.
    pub async fn forgot(&self, email: &str) -> Result<Uuid> {
        let body = Forgot {
            email: email.to_owned(),
        };
        let sent: CodeSent = self.post("auth/forgot", &body).await?;
        Ok(sent.id)
    }

    pub async fn reset(&self, id: Uuid, code: &str, password: &str) -> Result<()> {
        let body = Reset {
            id,
            code: code.to_owned(),
            password: password.to_owned(),
        };
        finish(self.http.post(self.url("auth/reset")).json(&body)).await
    }

    pub async fn logout(&self, token: &str) -> Result<()> {
        finish(self.signed_in(Method::POST, "auth/logout", token)).await
    }

    pub async fn rename(&self, token: &str, device: Uuid, name: &str) -> Result<()> {
        let body = Rename { name: name.to_owned() };
        let request = self.signed_in(Method::PATCH, &format!("devices/{device}"), token);
        finish(request.json(&body)).await
    }

    pub async fn remove(&self, token: &str, device: Uuid) -> Result<()> {
        finish(self.signed_in(Method::DELETE, &format!("devices/{device}"), token)).await
    }

    /// Asks someone to be friends, by email. Works the same whether or not they have an account.
    pub async fn invite(&self, token: &str, email: &str) -> Result<()> {
        let body = Invite {
            email: email.to_owned(),
        };
        finish(self.signed_in(Method::POST, "friends", token).json(&body)).await
    }

    pub async fn unfriend(&self, token: &str, friend: Uuid) -> Result<()> {
        finish(self.signed_in(Method::DELETE, &format!("friends/{friend}"), token)).await
    }

    pub async fn accept(&self, token: &str, request: Uuid) -> Result<()> {
        finish(self.signed_in(Method::PUT, &format!("friend-requests/{request}"), token)).await
    }

    /// Declines a received invitation, or takes back a sent one.
    pub async fn dismiss(&self, token: &str, request: Uuid) -> Result<()> {
        finish(self.signed_in(Method::DELETE, &format!("friend-requests/{request}"), token)).await
    }

    /// Lets a friend use one of this account's computers, or stops that.
    pub async fn share(&self, token: &str, device: Uuid, friend: Uuid, is_shared: bool) -> Result<()> {
        let method = if is_shared { Method::PUT } else { Method::DELETE };
        finish(self.signed_in(method, &format!("devices/{device}/friends/{friend}"), token)).await
    }

    async fn prove(&self, email: &str, computer: &Computer) -> Result<DeviceProof> {
        let response = send(self.http.get(self.url("auth/challenge"))).await?;
        let Challenge { challenge } = read(response).await?;
        let signature = computer.key.sign(&proof_message(&challenge, email));
        Ok(DeviceProof {
            name: computer.name.clone(),
            system: System::current(),
            key: HEXLOWER.encode(computer.key.public().as_bytes()),
            signature: HEXLOWER.encode(&signature.to_bytes()),
            challenge,
        })
    }

    async fn post<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize) -> Result<T> {
        read(send(self.http.post(self.url(path)).json(body)).await?).await
    }

    fn signed_in(&self, method: Method, path: &str, token: &str) -> RequestBuilder {
        self.http.request(method, self.url(path)).bearer_auth(token)
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/{path}", self.server)
    }
}

async fn send(request: RequestBuilder) -> Result<reqwest::Response> {
    request.send().await.map_err(|error| {
        tracing::warn!("request failed: {error}");
        Error::Unreachable
    })
}

async fn finish(request: RequestBuilder) -> Result<()> {
    let response = send(request).await?;
    match response.status() {
        status if status.is_success() => Ok(()),
        StatusCode::UNAUTHORIZED => Err(Error::SignedOut),
        _ => Err(refusal(response).await),
    }
}

async fn read<T: DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    if !response.status().is_success() {
        return Err(refusal(response).await);
    }
    response.json().await.map_err(|error| {
        tracing::warn!("the answer makes no sense: {error}");
        Error::Unreachable
    })
}

/// Proxies answer in HTML when the API is down, so only our own messages are shown.
async fn refusal(response: reqwest::Response) -> Error {
    let status = response.status();
    match response.json::<Failure>().await {
        Ok(failure) => Error::Refused(failure.error),
        Err(_) => {
            tracing::warn!("the server answered {status}");
            Error::Unreachable
        }
    }
}
