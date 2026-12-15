use std::{net::SocketAddr, time::Duration};

use orbist_protocol::RelayPost;

use super::push::{Relay, RelayPath};

const PATIENCE: Duration = Duration::from_secs(10);

pub(crate) fn relay_url(value: &str) -> Result<String, String> {
    let loopback = value.strip_prefix("http://").is_some_and(|rest| {
        let authority = rest.split('/').next().unwrap_or_default();
        authority
            .parse::<SocketAddr>()
            .is_ok_and(|address| address.ip().is_loopback())
    });
    if loopback || value.starts_with("https://") {
        Ok(value.trim_end_matches('/').to_owned())
    } else {
        Err("a push relay is an https:// address".to_owned())
    }
}

pub(crate) struct Hosted {
    agent: ureq::Agent,
    base: String,
}

impl Hosted {
    pub(crate) fn new(base: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(PATIENCE))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            agent,
            base: base.to_owned(),
        }
    }
}

impl Relay for Hosted {
    fn post(&self, path: RelayPath, post: &RelayPost) -> u16 {
        let route = match path {
            RelayPath::Push => "push",
            RelayPath::Withdraw => "withdraw",
        };
        let Ok(body) = serde_json::to_vec(post) else {
            return 0;
        };
        self.agent
            .post(format!("{}/v1/{route}", self.base))
            .header("content-type", "application/json")
            .send(&body[..])
            .map_or(0, |response| response.status().as_u16())
    }
}
