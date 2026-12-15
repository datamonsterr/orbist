use orbist_engine::execution::{Lease, LeaseError, import_login, lease, login};
use orbist_fleet::Durable;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Browser,
    Device,
}

#[derive(PartialEq, Eq)]
pub struct VerifiedLogin<'a> {
    pub challenge: [u8; 32],
    pub flow: Flow,
    pub screen: &'a str,
    pub target: &'a str,
    pub provider: &'a str,
    pub account: &'a str,
}

pub struct LoginAttempt<'a> {
    expected: VerifiedLogin<'a>,
    expires: u64,
}

impl<'a> LoginAttempt<'a> {
    pub fn start(
        flow: Flow,
        screen: &'a str,
        target: &'a str,
        provider: &'a str,
        account: &'a str,
        expires: u64,
    ) -> Result<Self, LeaseError> {
        if [screen, target, provider, account]
            .iter()
            .any(|v| v.is_empty() || v.len() > 256 || v.chars().any(char::is_control))
        {
            return Err(LeaseError::Unknown);
        }
        let mut challenge = [0; 32];
        getrandom::fill(&mut challenge).map_err(|_| LeaseError::Unknown)?;
        Ok(Self {
            expected: VerifiedLogin {
                challenge,
                flow,
                screen,
                target,
                provider,
                account,
            },
            expires,
        })
    }

    #[must_use]
    pub fn challenge(&self) -> [u8; 32] {
        self.expected.challenge
    }

    pub fn cancel(self) {}

    pub fn finish(
        self,
        journal: &mut impl Durable,
        verified: VerifiedLogin<'_>,
        now: u64,
    ) -> Result<Lease, LeaseError> {
        if now >= self.expires
            || verified != self.expected
            || lease(journal, verified.account)?.is_some()
            || login(journal, verified.account)?.is_some()
        {
            return Err(LeaseError::Stale);
        }
        import_login(
            journal,
            verified.account,
            verified.provider,
            verified.target,
            "device",
        )
    }
}
