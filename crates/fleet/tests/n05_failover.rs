#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::{links, replica, scratch, topology};
use orbist_domain::recovery::PromotionBlock;
use orbist_fleet::{
    Durable, Fence, Link, OrderError, Replica, ReplicaError, Replicated, Takeover, approve, revoke,
    spend,
};
use orbist_store::{Change, Record, Scope, Store};

fn task(key: &str, state: &str) -> [Change; 1] {
    [Change::Put(Record {
        scope: Scope::Requests,
        key: key.into(),
        updated_at: 1,
        value: state.into(),
    })]
}

fn keys(link: &Link) -> Vec<String> {
    link.lock()
        .records(Scope::Requests)
        .unwrap()
        .into_iter()
        .map(|record| record.key)
        .collect()
}

fn fleet(data: &[&str], witness: Option<&str>) -> Vec<Link> {
    let topology = topology(data, witness);
    data.iter()
        .copied()
        .chain(witness)
        .map(|id| Link::new(replica(id, &topology)))
        .collect()
}

#[test]
fn run_standalone_home() {
    let path = scratch("alone").join("orbist.redb");
    let single = topology(&["a"], None);
    let mut home = Replica::open("a", Store::open(&path).unwrap(), single.clone()).unwrap();
    home.submit(&task("ORB-1", "unfinished"), &mut [] as &mut [Link])
        .unwrap();
    drop(home);

    let mut home = Replica::open("a", Store::open(&path).unwrap(), single).unwrap();
    assert_eq!(home.authority(), Some(1));
    assert_eq!(home.records(Scope::Requests).unwrap()[0].key, "ORB-1");
    home.submit(&task("ORB-1", "finished"), &mut [] as &mut [Link])
        .unwrap();
    assert!(matches!(
        home.campaign(&mut [] as &mut [Link]),
        Err(ReplicaError::Blocked(PromotionBlock::MajorityRequired) | ReplicaError::AlreadyLeading)
    ));
    assert!(matches!(
        Store::open(&path),
        Err(orbist_store::StoreError::Locked)
    ));
}

#[test]
fn acknowledgment_needs_the_promised_copies() {
    let fleet = fleet(&["a", "b"], Some("w"));
    let (a, b, w) = (&fleet[0], &fleet[1], &fleet[2]);
    b.sever();
    assert!(matches!(
        a.lock().submit(&task("r1", "asked"), &mut links(&[b, w])),
        Err(ReplicaError::Unreplicated)
    ));
    assert_eq!(keys(a), Vec::<String>::new());
    b.restore();
    a.lock().replicate(&mut links(&[b, w])).unwrap();
    assert_eq!(keys(a), ["r1"]);
    assert_eq!(keys(b), ["r1"]);
    assert_eq!(keys(w), Vec::<String>::new());
}

#[test]
fn a_majority_elects_a_current_standby_and_fences_the_old_leader() {
    let fleet = fleet(&["a", "b", "c"], None);
    let (a, b, c) = (&fleet[0], &fleet[1], &fleet[2]);
    a.lock()
        .submit(&task("r1", "asked"), &mut links(&[b]))
        .unwrap();

    assert!(matches!(
        c.lock().campaign(&mut links(&[b])),
        Err(ReplicaError::Blocked(PromotionBlock::StaleData))
    ));
    assert_eq!(b.lock().campaign(&mut links(&[c])).unwrap(), 3);
    assert_eq!(keys(c), ["r1"]);
    assert!(matches!(
        a.lock().submit(&task("r2", "stale"), &mut links(&[b, c])),
        Err(ReplicaError::NotLeader)
    ));
    assert_eq!(a.lock().authority(), None);
    assert_eq!(keys(a), ["r1"]);
}

#[test]
fn a_minority_never_leads_and_workers_never_vote() {
    let fleet = fleet(&["a", "b", "c"], None);
    let b = &fleet[1];
    let worker = Link::new(replica("x", &topology(&["x"], None)));
    assert!(matches!(
        b.lock().campaign(&mut links(&[&worker])),
        Err(ReplicaError::Blocked(PromotionBlock::MajorityRequired))
    ));
    assert_eq!(b.lock().authority(), None);
}

#[test]
fn a_witness_votes_but_never_leads() {
    let fleet = fleet(&["a", "b"], Some("w"));
    let (a, b, w) = (&fleet[0], &fleet[1], &fleet[2]);
    a.lock()
        .submit(&task("r1", "asked"), &mut links(&[b, w]))
        .unwrap();
    assert!(matches!(
        w.lock().campaign(&mut links(&[a, b])),
        Err(ReplicaError::Blocked(PromotionBlock::IneligibleCandidate))
    ));
    b.lock().campaign(&mut links(&[w])).unwrap();
    assert!(matches!(
        b.lock().submit(&task("r2", "alone"), &mut links(&[w])),
        Err(ReplicaError::Unreplicated)
    ));
}

#[test]
fn two_machines_need_a_confirmed_fenced_takeover() {
    let fleet = fleet(&["a", "b"], None);
    let (a, b) = (&fleet[0], &fleet[1]);
    a.lock()
        .submit(&task("r1", "asked"), &mut links(&[b]))
        .unwrap();
    assert!(matches!(
        b.lock().campaign(&mut links(&[a])),
        Err(ReplicaError::Blocked(
            PromotionBlock::HandoffOrManualRecoveryRequired
        ))
    ));
    assert!(matches!(
        b.lock().take_over(
            Takeover::Manual { confirmed: false },
            Some(&Fence::VerifiedOff)
        ),
        Err(ReplicaError::Unconfirmed)
    ));
    assert!(matches!(
        b.lock()
            .take_over(Takeover::Manual { confirmed: true }, None),
        Err(ReplicaError::Blocked(PromotionBlock::PriorLeaderUnfenced))
    ));
    let receipt = a.lock().fence(2).unwrap();
    b.lock()
        .take_over(
            Takeover::Manual { confirmed: true },
            Some(&Fence::Receipt(receipt)),
        )
        .unwrap();
    b.lock()
        .submit(&task("r2", "alone"), &mut [] as &mut [Link])
        .unwrap();
    assert!(matches!(
        a.lock().submit(&task("r3", "old"), &mut links(&[b])),
        Err(ReplicaError::NotLeader)
    ));
}

#[test]
fn promoted_home_reports_confirmed_checkpoint_and_pending_tip() {
    let peers = fleet(&["a", "b"], Some("w"));
    let (a, b, witness) = (&peers[0], &peers[1], &peers[2]);
    a.lock()
        .submit(&task("r1", "saved"), &mut links(&[b, witness]))
        .unwrap();
    let mut home = b.lock();
    home.campaign(&mut links(&[witness])).unwrap();
    // Promotion appends a barrier and clears peer matches until the old home replies.
    let promoted = home.standby_status();
    assert_eq!(
        (promoted.commit_index, promoted.tip, promoted.standby_behind),
        (1, 2, 2)
    );
    for _ in 0..2 {
        assert!(matches!(
            home.submit(&task("r2", "pending"), &mut links(&[witness])),
            Err(ReplicaError::Unreplicated)
        ));
    }
    let view = home.standby_status();
    assert_eq!((view.commit_index, view.standby_behind), (1, 4));
    assert_eq!(view.tip, 4);
}

#[test]
fn manual_fence_requires_a_current_pair_and_persists_the_successor() {
    let topology = topology(&["a", "b"], None);
    let path = scratch("manual-fence").join("home.redb");
    let open =
        || Link::new(Replica::open("a", Store::open(&path).unwrap(), topology.clone()).unwrap());
    let a = open();
    let b = Link::new(replica("b", &topology));
    let mut follower = Replicated::new(b.clone(), links(&[&a]));
    assert!(follower.manual_takeover(true).is_err());
    a.lock()
        .submit(&task("r1", "saved"), &mut links(&[&b]))
        .unwrap();
    assert!(follower.manual_takeover(false).is_err());
    assert!(a.lock().authority().is_some());
    follower.manual_takeover(true).unwrap();
    drop(follower);
    drop(a);
    let prior = open();
    assert_eq!(prior.lock().redirect(), "b");
    assert!(matches!(
        prior.lock().submit(&task("r2", "old"), &mut links(&[&b])),
        Err(ReplicaError::NotLeader)
    ));
    let voters = fleet(&["a", "b"], Some("w"));
    let mut follower = Replicated::new(voters[1].clone(), links(&[&voters[0]]));
    voters[0]
        .lock()
        .submit(&[], &mut links(&[&voters[1]]))
        .unwrap();
    assert!(follower.manual_takeover(true).is_err());
    assert!(voters[0].lock().authority().is_some());
}

#[test]
fn planned_handoff_leaves_one_writer() {
    let fleet = fleet(&["a", "b"], None);
    let (a, b) = (&fleet[0], &fleet[1]);
    a.lock()
        .submit(&task("r1", "asked"), &mut links(&[b]))
        .unwrap();
    b.sever();
    assert!(a.lock().hand_off(&mut b.clone()).is_err());
    assert_eq!(a.lock().authority(), Some(1));
    b.restore();
    a.lock().hand_off(&mut b.clone()).unwrap();
    assert_eq!(a.lock().authority(), None);
    assert_eq!(b.lock().authority(), Some(2));
    b.lock()
        .submit(&task("r2", "new"), &mut links(&[a]))
        .unwrap();
    assert_eq!(keys(a), ["r1", "r2"]);
}

#[test]
fn equal_generation_claimants_hold_writes_until_one_is_fenced() {
    let fleet = fleet(&["a", "b"], None);
    let (a, b) = (&fleet[0], &fleet[1]);
    a.lock().observe_claim(1, "b").unwrap();
    assert!(matches!(
        a.lock().submit(&task("r1", "asked"), &mut links(&[b])),
        Err(ReplicaError::Contested)
    ));
    let receipt = b.lock().fence(2).unwrap();
    a.lock().choose_self(&Fence::Receipt(receipt)).unwrap();
    a.lock()
        .submit(&task("r1", "asked"), &mut links(&[b]))
        .unwrap();
}

#[test]
fn a_successor_honors_spent_and_revoked_approvals() {
    let fleet = fleet(&["a", "b", "c"], None);
    let (a, b, c) = (&fleet[0], &fleet[1], &fleet[2]);
    let mut home = Replicated::new(a.clone(), links(&[b, c]));
    approve(&mut home, "once", "git push").unwrap();
    approve(&mut home, "withdrawn", "git push").unwrap();
    spend(&mut home, "once", "git push").unwrap();
    revoke(&mut home, "withdrawn").unwrap();

    b.lock().campaign(&mut links(&[c])).unwrap();
    let mut successor = Replicated::new(b.clone(), links(&[c]));
    assert!(matches!(
        spend(&mut successor, "once", "git push"),
        Err(OrderError::Spent)
    ));
    assert!(matches!(
        spend(&mut successor, "withdrawn", "git push"),
        Err(OrderError::Revoked)
    ));
    approve(&mut successor, "narrow", "git fetch").unwrap();
    assert!(matches!(
        spend(&mut successor, "narrow", "git push"),
        Err(OrderError::OutOfScope)
    ));
}

#[test]
fn planned_handoff_works_with_three_voters() {
    let fleet = fleet(&["a", "b", "c"], None);
    let (a, b, c) = (&fleet[0], &fleet[1], &fleet[2]);
    a.lock()
        .submit(&task("r1", "queued"), &mut links(&[b, c]))
        .unwrap();
    a.lock().hand_off(&mut b.clone()).unwrap();
    assert_eq!(a.lock().authority(), None);
    assert_eq!(b.lock().authority(), Some(2));
    b.lock()
        .submit(&task("r2", "queued"), &mut links(&[a, c]))
        .unwrap();
}

#[test]
fn takeover_shortcuts_need_their_preconditions() {
    let fleet = fleet(&["a", "b"], None);
    let (a, b) = (&fleet[0], &fleet[1]);
    assert!(matches!(
        b.lock()
            .take_over(Takeover::Planned, Some(&Fence::VerifiedOff)),
        Err(ReplicaError::Blocked(PromotionBlock::PriorLeaderUnfenced))
    ));
    assert!(matches!(
        b.lock().choose_self(&Fence::VerifiedOff),
        Err(ReplicaError::Blocked(
            PromotionBlock::HandoffOrManualRecoveryRequired
        ))
    ));
    assert_eq!(a.lock().authority(), Some(1));
    assert_eq!(b.lock().authority(), None);
}

#[test]
fn rival_claimants_meeting_hold_both_sides() {
    let first = Link::new(replica("a", &topology(&["a", "b"], None)));
    let second = Link::new(replica("b", &topology(&["b", "a"], None)));
    assert!(matches!(
        first.lock().replicate(&mut links(&[&second])),
        Err(ReplicaError::Contested)
    ));
    for claimant in [&first, &second] {
        assert!(matches!(
            claimant
                .lock()
                .submit(&task("r1", "queued"), &mut [] as &mut [Link]),
            Err(ReplicaError::Contested)
        ));
    }
}

#[test]
fn a_deposed_leader_can_be_elected_again() {
    let fleet = fleet(&["a", "b", "c"], None);
    let (a, b, c) = (&fleet[0], &fleet[1], &fleet[2]);
    c.sever();
    a.lock()
        .submit(&task("r1", "queued"), &mut links(&[b]))
        .unwrap();
    c.restore();
    c.lock().campaign(&mut links(&[b])).unwrap_err();
    assert!(matches!(
        a.lock().replicate(&mut links(&[c])),
        Err(ReplicaError::NotLeader)
    ));
    b.sever();
    a.lock().campaign(&mut links(&[b, c])).unwrap();
}

#[test]
fn a_witness_appointed_later_can_break_the_tie() {
    let fleet = fleet(&["a", "b"], None);
    let (a, b) = (&fleet[0], &fleet[1]);
    let w = Link::new(replica("w", &topology(&["a"], None)));
    a.lock()
        .submit(&task("r0", "asked"), &mut links(&[b]))
        .unwrap();
    a.lock().appoint_witness("w", &mut links(&[b, &w])).unwrap();
    a.lock()
        .submit(&task("r1", "asked"), &mut links(&[b, &w]))
        .unwrap();
    assert_eq!(keys(&w), Vec::<String>::new());
    a.sever();
    b.lock().campaign(&mut links(&[a, &w])).unwrap();
}

struct Unreachable {
    id: &'static str,
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl orbist_fleet::Follower for Unreachable {
    fn id(&self) -> &str {
        self.id
    }

    fn call(&self, _request: orbist_fleet::Request) -> Option<orbist_fleet::Reply> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(400));
        None
    }
}

#[test]
fn partitioned_home_answers_publication_checks_without_waiting_on_voters() {
    use orbist_fleet::{Durable, Tick, Watchdog};
    use std::{
        sync::{Arc, atomic::AtomicUsize, atomic::Ordering},
        time::{Duration, Instant},
    };

    let voters = fleet(&["a", "b"], Some("w"));
    let [a, b, w] = [&voters[0], &voters[1], &voters[2]];
    assert_eq!(a.lock().authority(), Some(1));
    assert!(a.confirm(&links(&[b, w])));
    let calls = Arc::new(AtomicUsize::new(0));
    let unreachable = || {
        ["b", "w"].map(|id| Unreachable {
            id,
            calls: Arc::clone(&calls),
        })
    };
    let home = Replicated::new(a.clone(), unreachable().into());

    let started = Instant::now();
    for _ in 0..50 {
        assert!(home.confirms_authority(1));
    }
    assert!(started.elapsed() < Duration::from_millis(200));
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let beating = {
        let a = a.clone();
        let mut peers = unreachable();
        std::thread::spawn(move || Watchdog::default().tick(&a, &mut peers, Duration::from_secs(5)))
    };
    while calls.load(Ordering::SeqCst) < 3 {
        std::thread::sleep(Duration::from_millis(10));
    }
    let checked = Instant::now();
    home.confirms_authority(1);
    assert!(checked.elapsed() < Duration::from_millis(200));
    assert_eq!(beating.join().unwrap().unwrap(), Tick::Leading);
    assert!(!home.confirms_authority(1));
    assert!(!a.confirm(&[] as &[Link]));
    assert!(a.confirm(&links(&[b, w])));
    assert!(home.confirms_authority(1));
}
