use iroh_relay::server::{Access, AccessControl, ClientRequest};

/// Admits only apps that know the token. Without it, anyone could send their traffic through this server.
/// Once accounts exist, the API will decide for each device instead.
pub struct SharedToken(String);

impl SharedToken {
    pub fn new(token: String) -> Self {
        Self(token)
    }
}

impl std::fmt::Debug for SharedToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharedToken")
    }
}

impl AccessControl for SharedToken {
    async fn on_connect(&self, request: &ClientRequest) -> Access {
        if request.auth_token().is_some_and(|token| token == self.0) {
            Access::Allow
        } else {
            Access::Deny { reason: None }
        }
    }
}
