use std::cmp::Reverse;

pub const UNCAPPED: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Barrier {
    Disabled,
    SignedOut,
    OutOfScope,
    CoolingDown,
    HostIneligible,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountState<'a> {
    pub id: &'a str,
    pub barrier: Option<Barrier>,
    pub reserved_for_interactive: bool,
    pub active: u32,
    pub cap: u32,
    pub headroom: u32,
    pub burn: u32,
    pub resets_in: u64,
    pub local_holder: bool,
    pub warm: bool,
    pub priority: u32,
    pub last_used: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice<'a> {
    Auto,
    Pinned { account: &'a str, failover: bool },
}

#[derive(Debug, Clone, Copy)]
pub struct AccountRequest {
    pub interactive: bool,
    pub demand: u64,
}

#[must_use]
pub fn eligible(account: &AccountState<'_>, request: AccountRequest, pinned: bool) -> bool {
    account.barrier.is_none()
        && account.active < account.cap
        && account.headroom > 0
        && u64::from(account.headroom) >= request.demand
        && (!account.reserved_for_interactive || request.interactive || pinned)
}

#[must_use]
pub fn rank_accounts<'a>(
    accounts: &[AccountState<'a>],
    request: AccountRequest,
    choice: Choice<'_>,
) -> Vec<&'a str> {
    let mut fitting: Vec<&AccountState<'a>> = accounts
        .iter()
        .filter(|account| match choice {
            Choice::Auto => eligible(account, request, false),
            Choice::Pinned {
                account: pinned, ..
            } => account.id == pinned && eligible(account, request, true),
        })
        .collect();
    fitting.sort_by_key(|account| {
        (
            account.burn,
            account.resets_in,
            !account.local_holder,
            !account.warm,
            account.active,
            Reverse(account.priority),
            account.last_used,
            Reverse(account.headroom),
            account.id,
        )
    });
    fitting.into_iter().map(|account| account.id).collect()
}

#[must_use]
pub fn widest_sibling<'a>(
    accounts: &[AccountState<'a>],
    request: AccountRequest,
    exhausted: &str,
) -> Option<&'a str> {
    accounts
        .iter()
        .filter(|account| account.id != exhausted && eligible(account, request, false))
        .max_by_key(|account| (account.headroom, Reverse(account.id)))
        .map(|account| account.id)
}

#[test]
fn spread_thirty_launches() {
    let mut accounts = ["c", "a", "b"].map(|id| AccountState {
        id,
        barrier: None,
        reserved_for_interactive: false,
        active: 0,
        cap: 30,
        headroom: 100,
        burn: 0,
        resets_in: 1,
        local_holder: true,
        warm: false,
        priority: 0,
        last_used: 0,
    });
    for i in 0..30 {
        let ranked = rank_accounts(
            &accounts,
            AccountRequest {
                interactive: false,
                demand: 1,
            },
            Choice::Auto,
        );
        let id = ranked[0].to_owned();
        assert_eq!(id, ["a", "b", "c"][i % 3]);
        accounts.iter_mut().find(|a| a.id == id).unwrap().active += 1;
    }
    assert!(accounts.iter().all(|a| a.active == 10));
}
