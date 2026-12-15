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

fn rank(offer: &Offer<'_>) -> (Reverse<u32>, u32, Reverse<(bool, bool)>, u64) {
    (
        Reverse(offer.quality),
        offer.expected_retries,
        Reverse((offer.reusable(), offer.local_files)),
        offer.cost,
    )
}

#[must_use]
pub fn leaders<'a>(offers: &[Offer<'a>]) -> Vec<Pick<'a>> {
    let Some(best) = offers.iter().map(rank).min() else {
        return Vec::new();
    };
    let mut leading: Vec<Pick<'a>> = offers
        .iter()
        .filter(|offer| rank(offer) == best)
        .map(|offer| Pick {
            id: offer.id,
            reuse_session: offer.reusable(),
        })
        .collect();
    leading.sort_by_key(|pick| pick.id);
    leading
}

#[must_use]
pub fn prefer<'a>(offers: &[Offer<'a>]) -> Option<Pick<'a>> {
    leaders(offers).into_iter().next()
}
