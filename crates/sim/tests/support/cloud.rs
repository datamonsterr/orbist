use orbist_cloud::*;

#[derive(Default)]
pub struct PlatformLog(pub Vec<(Destination, Binding)>);

impl Platform for PlatformLog {
    fn ensure(&mut self, destination: Destination, binding: Binding) -> Result<Id, Reason> {
        self.0.push((destination, binding));
        Id::new(self.0.len() as u64)
    }
}

pub struct Identity;
impl OidcClient for Identity {
    fn authenticate(&self, issuer: Issuer, nonce: &[u8; 32]) -> Result<Claims, Reason> {
        Ok(Claims {
            issuer,
            subject: "owner".into(),
            audience: "orbist".into(),
            email: "owner@example.invalid".into(),
            nonce: *nonce,
            expires: 20,
        })
    }
    fn discover(&self, _: &Subject) -> Result<Vec<Id>, Reason> {
        Ok(vec![Id::default(), Id::new(2)?])
    }
}
