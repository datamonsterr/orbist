use std::cmp::Reverse;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    Authorized,
    Unauthorized,
}

#[derive(Debug, Clone, Copy)]
pub struct Offer<'a> {
    pub id: &'a str,
    pub quality: u32,
    pub expected_retries: u32,
    pub cost: u64,
    pub warm: Option<Session>,
    pub local_files: bool,
}

impl Offer<'_> {
    fn reusable(self) -> bool {
        self.warm == Some(Session::Authorized)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pick<'a> {
    pub id: &'a str,
    pub reuse_session: bool,
}

#[must_use]
pub fn prefer<'a>(offers: &[Offer<'a>]) -> Option<Pick<'a>> {
    offers
        .iter()
        .min_by_key(|offer| {
            (
                Reverse(offer.quality),
                offer.expected_retries,
                Reverse((offer.reusable(), offer.local_files)),
                offer.cost,
                offer.id,
            )
        })
        .map(|offer| Pick {
            id: offer.id,
            reuse_session: offer.reusable(),
        })
}
