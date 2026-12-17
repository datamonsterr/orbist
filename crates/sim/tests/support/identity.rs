use orbist_cloud::*;
pub struct Identity;
impl OidcClient for Identity {
    fn authenticate(&self, issuer: Issuer, nonce: &[u8; 32]) -> Result<Claims, Reason> {
        Ok(Claims {
            issuer,
            subject: "owner".into(),
            audience: "orbist".into(),
            login: None,
            email: "owner@example.invalid".into(),
            nonce: *nonce,
            expires: 20,
        })
    }
    fn discover(&self, _: &Subject) -> Result<Vec<Id>, Reason> {
        Ok(vec![Id::default(), Id::new(2)?])
    }
}
