use crate::{Id, Reason, random};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Issuer {
    GitHub,
    Google,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subject {
    pub issuer: Issuer,
    pub subject: String,
}

#[derive(Debug)]
pub struct Claims {
    pub issuer: Issuer,
    pub audience: String,
    pub subject: String,
    pub email: String,
    pub login: Option<String>,
    pub nonce: [u8; 32],
    pub expires: u64,
}

pub trait OidcClient {
    fn authenticate(&self, issuer: Issuer, nonce: &[u8; 32]) -> Result<Claims, Reason>;
    fn discover(&self, subject: &Subject) -> Result<Vec<Id>, Reason>;
    fn audience(&self, _: Issuer) -> Option<String> {
        None
    }
    fn available(&self, _: Issuer) -> bool {
        orbist_trace::skip!("Clients without provider configuration support both issuers");
        true
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct IdentityView {
    pub subject: Subject,
    pub display_name: String,
    pub locked: Vec<Id>,
}

#[derive(Clone, Copy)]
pub enum SignIn {
    Skip,
    Provider(Issuer),
}

#[derive(Default, Serialize, Deserialize)]
pub struct Profile {
    skipped: bool,
    signed_in: Option<Subject>,
}

impl Profile {
    #[must_use]
    pub fn prompt(&self, required: bool) -> bool {
        self.signed_in.is_none() && (required || !self.skipped)
    }
    pub fn sign_in(
        &mut self,
        choice: SignIn,
        client: &dyn OidcClient,
        audience: &str,
        now: u64,
    ) -> Result<Option<IdentityView>, Reason> {
        orbist_trace::skip!("The service records sign-in without personal claims or credentials");
        let SignIn::Provider(issuer) = choice else {
            self.skipped = true;
            self.signed_in = None;
            return Ok(None);
        };
        let nonce = random();
        let claims = client.authenticate(issuer, &nonce)?;
        if claims.issuer != issuer
            || claims.nonce != nonce
            || audience.is_empty()
            || claims.audience != audience
            || claims.expires <= now
            || claims.subject.trim().is_empty()
            || claims.subject.len() > 255
            || claims.subject.contains(char::is_control)
        {
            return Err(Reason::Denied);
        }
        let subject = Subject {
            issuer,
            subject: claims.subject,
        };
        let locked = client.discover(&subject)?;
        self.signed_in = Some(Subject {
            issuer,
            subject: subject.subject.clone(),
        });
        let display_name = claims
            .login
            .into_iter()
            .chain([claims.email])
            .find(|name| {
                !name.trim().is_empty() && name.len() <= 255 && !name.contains(char::is_control)
            })
            .unwrap_or_else(|| subject.subject.clone());
        Ok(Some(IdentityView {
            subject,
            display_name,
            locked,
        }))
    }
}
