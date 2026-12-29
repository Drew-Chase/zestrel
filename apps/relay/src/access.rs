use iroh_relay::server::{Access, AccessControl, ClientRequest};
use zestrel_hosting::RelayPasses;

/// Admits only computers with a pass from the API. Otherwise anyone could send their traffic through this server.
#[derive(Debug)]
pub struct Passes(pub RelayPasses);

impl AccessControl for Passes {
    async fn on_connect(&self, request: &ClientRequest) -> Access {
        let key = request.endpoint_id();
        if request
            .auth_token()
            .is_some_and(|pass| self.0.is_valid(&pass, key.as_bytes()))
        {
            Access::Allow
        } else {
            Access::Deny { reason: None }
        }
    }
}
