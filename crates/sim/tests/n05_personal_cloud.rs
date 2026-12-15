use orbist_domain::recovery::PromotionBlock;
use orbist_fleet::{
    CloudWitness, Follower, Link, Replica, ReplicaError, Reply, Request, Topology, consensus::Node,
};
use orbist_store::{Change, Record, Scope, Store};
type Test = Result<(), Box<dyn std::error::Error>>;
fn topology() -> Topology {
    Topology {
        data_voters: vec!["a".into(), "b".into()],
        witness: Some("w".into()),
    }
}
fn change(scope: Scope) -> [Change; 1] {
    [Change::Put(Record {
        scope,
        key: "event".into(),
        value: 1.into(),
        updated_at: 1,
    })]
}

#[test]
fn witness_partition() -> Test {
    let dir = tempfile::tempdir()?;
    let mut a = Replica::open("a", Store::open(&dir.path().join("a"))?, topology())?;
    let b = Link::new(Replica::open(
        "b",
        Store::open(&dir.path().join("b"))?,
        topology(),
    )?);
    let w = CloudWitness::open(Store::open(&dir.path().join("w"))?, "home", &topology())?;
    let channel = w.channel("home", "a");
    let mut peers: [&dyn Follower; 2] = [&b, &channel];
    a.submit(&change(Scope::Requests), &mut peers)?;
    let worker = Link::new(Replica::open(
        "worker",
        Store::open(&dir.path().join("worker"))?,
        topology(),
    )?);
    let mut standby = b.lock();
    assert!(matches!(
        standby.campaign(&mut [worker]),
        Err(ReplicaError::Blocked(PromotionBlock::MajorityRequired))
    ));
    let mut peers = [w.channel("home", "b")];
    standby.campaign(&mut peers)?;
    assert_eq!(standby.election().ok_or("missing")?.votes, ["b", "w"]);
    assert!(matches!(
        standby.submit(&change(Scope::Requests), &mut peers),
        Err(ReplicaError::Unreplicated)
    ));
    assert!(!standby.holds("w"));
    Ok(())
}

#[test]
fn stale_standby() -> Test {
    for scope in [Scope::Requests, Scope::Approvals, Scope::Attempts] {
        let dir = tempfile::tempdir()?;
        let mut a = Replica::open("a", Store::open(&dir.path().join("a"))?, topology())?;
        let b = Link::new(Replica::open(
            "b",
            Store::open(&dir.path().join("b"))?,
            topology(),
        )?);
        let w = CloudWitness::open(Store::open(&dir.path().join("w"))?, "home", &topology())?;
        a.submit(&change(scope), &mut [b])?;
        a.replicate(&mut [w.channel("home", "a")])?;
        let mut stale = Replica::open("b", Store::open(&dir.path().join("stale"))?, topology())?;
        assert!(matches!(
            stale.campaign(&mut [w.channel("home", "b")]),
            Err(ReplicaError::Blocked(PromotionBlock::StaleData))
        ));
        assert!(stale.authority().is_none());
    }
    Ok(())
}

#[test]
fn witness_loss() -> Test {
    let mut a = Node::<u8>::new("a", topology());
    let mut b = Node::<u8>::new("b", topology());
    let request = b.campaign(1).map_err(|_| "campaign")?;
    let reply = a.on_vote(&request);
    assert!(b.on_vote_reply(&reply).map_err(|_| "votes")?);
    assert!(a.propose(3).is_err());
    assert!(a.authority().is_none());
    let dir = tempfile::tempdir()?;
    let w = CloudWitness::open(Store::open(&dir.path().join("w"))?, "home", &topology())?;
    let peer = w.channel("home", "b");
    assert!(matches!(
        peer.call(Request::Status),
        Some(Reply::Status { .. })
    ));
    assert!(b.append_for("w").is_none());
    let append = b.append_for("a").ok_or("missing catchup")?;
    let reply = a.on_append(append);
    b.on_append_reply(&reply).map_err(|_| "replication")?;
    assert_eq!(a.leader(), "b");
    assert!(a.authority().is_none());
    Ok(())
}

#[test]
fn witness_down_refuses_one_data_voter_alone() -> Test {
    let mut a = Node::<u8>::new("a", topology());
    let mut b = Node::<u8>::new("b", topology());
    let alone = b.campaign(1).map_err(|_| "campaign")?;
    assert!(b.authority().is_none());
    assert!(b.propose(1).is_err());
    let reply = a.on_vote(&alone);
    assert!(b.on_vote_reply(&reply).map_err(|_| "votes")?);
    assert!(b.authority().is_some());
    Ok(())
}
