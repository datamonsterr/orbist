use std::cmp::Reverse;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quota {
    Unknown,
    Stale(u64),
    Fresh(u64),
}

#[derive(Debug, Clone, Copy)]
pub struct Subscription<'a> {
    pub account: &'a str,
    pub quota: Quota,
    pub resets_in: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortage {
    pub demand: u64,
    pub resets_in: Option<u64>,
}

pub fn plan<'a>(demand: u64, subscriptions: &[Subscription<'a>]) -> Result<&'a str, Shortage> {
    subscriptions
        .iter()
        .filter(|known| matches!(known.quota, Quota::Fresh(left) if left >= demand))
        .min_by_key(|known| {
            let headroom = match known.quota {
                Quota::Fresh(left) | Quota::Stale(left) => left,
                Quota::Unknown => 0,
            };
            (
                known.resets_in.unwrap_or(u64::MAX),
                Reverse(headroom),
                known.account,
            )
        })
        .map(|known| known.account)
        .ok_or_else(|| Shortage {
            demand,
            resets_in: subscriptions
                .iter()
                .filter(|known| matches!(known.quota, Quota::Fresh(_)))
                .filter_map(|known| known.resets_in)
                .min(),
        })
}

#[must_use]
pub fn estimate(samples: &[u64], threshold: usize, fallback: u64) -> u64 {
    if samples.len() < threshold {
        return fallback;
    }
    let mut ordered = samples.to_vec();
    ordered.sort_unstable();
    ordered.get(ordered.len() / 2).copied().unwrap_or(fallback)
}
