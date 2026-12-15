use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;

use super::scrub::{Scrubbed, Scrubber};

pub trait Endpoint {
    fn open(&mut self, address: &str, key: &SecretString) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EndpointProfile {
    name: String,
    address: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reviewed(EndpointProfile);

#[derive(Debug, thiserror::Error)]
pub enum EndpointError {
    #[error("the profile could not be read")]
    Unreadable,
    #[error("keys are only sent over https or to this machine")]
    Insecure,
    #[error("the destination changed since it was reviewed")]
    Changed,
    #[error("the connection failed")]
    Failed(Scrubbed),
    #[error("the connection failed and its output could not be scrubbed")]
    Unreportable,
}

fn safe(address: &str) -> bool {
    let loopback = address.strip_prefix("http://").is_some_and(|rest| {
        let authority = rest.split('/').next().unwrap_or_default();
        let host = authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host);
        matches!(host, "127.0.0.1" | "localhost" | "[::1]")
    });
    loopback || address.starts_with("https://")
}

impl EndpointProfile {
    pub fn at(name: &str, address: &str) -> Result<Self, EndpointError> {
        Self {
            name: name.to_owned(),
            address: address.to_owned(),
        }
        .checked()
    }

    pub fn from_file(content: &str) -> Result<Self, EndpointError> {
        serde_json::from_str::<Self>(content)
            .map_err(|_| EndpointError::Unreadable)?
            .checked()
    }

    fn checked(self) -> Result<Self, EndpointError> {
        if safe(&self.address) {
            Ok(self)
        } else {
            Err(EndpointError::Insecure)
        }
    }

    #[must_use]
    pub fn review(&self) -> Reviewed {
        Reviewed(self.clone())
    }
}

pub fn open_reviewed(
    endpoint: &mut impl Endpoint,
    reviewed: &Reviewed,
    current: &EndpointProfile,
    key: &SecretString,
) -> Result<(), EndpointError> {
    if reviewed.0 != *current {
        return Err(EndpointError::Changed);
    }
    endpoint.open(&current.address, key).map_err(|reason| {
        let secrets = [SecretString::from(key.expose_secret().to_owned())];
        Scrubber::new(secrets).map_or(EndpointError::Unreportable, |scrubber| {
            EndpointError::Failed(scrubber.text(&reason))
        })
    })
}
