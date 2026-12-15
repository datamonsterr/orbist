#[allow(clippy::unwrap_used)]
mod common;
use orbist_fleet::{
    CloudWitness, Follower, Reply, Request,
    consensus::{Ballot, Node},
};
use orbist_store::{Scope, Store};

#[test]
fn vote_only() -> Result<(), Box<dyn std::error::Error>> {
    let path = common::scratch("cloud").join("vote");
    let topology = common::topology(&["a", "b"], Some("w"));
    let mut a = Node::<u8>::new("a", topology.clone());
    let mut b = Node::<u8>::new("b", topology.clone());
    let mut w = Node::<u8>::new("w", topology.clone());
    assert!(w.campaign(1).is_err());
    assert!(w.propose(42).is_err());
    assert!(a.propose(7).is_ok());
    assert!(a.append_for("w").is_none());
    let request = b.campaign(2).map_err(|_| "campaign")?;
    a.observe_claim(2, "b");
    let competing = a.campaign(2).map_err(|_| "campaign")?;
    for _ in 0..2 {
        let service = CloudWitness::open(Store::open(&path)?, "space", &topology)?;
        let channel = service.channel("space", "b");
        assert!(
            service
                .channel("wrong", "b")
                .call(Request::Vote(request.clone()))
                .is_none()
        );
        assert!(
            service
                .channel("space", "a")
                .call(Request::Vote(request.clone()))
                .is_none()
        );
        let Some(Reply::Vote(reply)) = channel.call(Request::Vote(request.clone())) else {
            return Err("no vote".into());
        };
        assert_eq!(reply.ballot, Ballot::Granted);
        let Some(Reply::Vote(reply)) = service
            .channel("space", "a")
            .call(Request::Vote(competing.clone()))
        else {
            return Err("no rejection".into());
        };
        assert_eq!(reply.ballot, Ballot::Refused);
        assert!(channel.call(Request::Member("dispatch".into())).is_none());
        assert!(
            channel
                .call(Request::Stage {
                    moving: "x".into(),
                    projects: vec![]
                })
                .is_none()
        );
    }
    let store = Store::open(&path)?;
    assert_eq!(store.records(Scope::Log)?, vec![]);
    assert_eq!(store.records(Scope::Checkpoints)?, vec![]);
    assert_eq!(store.records(Scope::Consensus)?.len(), 1);
    Ok(())
}

#[test]
fn replacing_a_witness_requires_both_data_voters() -> Result<(), Box<dyn std::error::Error>> {
    let topology = common::topology(&["a", "b"], Some("old"));
    let mut a = Node::<u8>::new("a", topology.clone());
    let mut b = Node::<u8>::new("b", topology);
    assert!(a.readmit("old").is_err());
    a.appoint_witness("new").map_err(|_| "appointment")?;
    assert!(a.watermark_for("new").is_none());
    let response = b.on_append(a.append_for("b").ok_or("no proposal")?);
    assert!(b.campaign(1).is_err());
    a.on_append_reply(&response).map_err(|_| "no commit")?;
    assert!(a.watermark_for("old").is_none());
    assert!(a.watermark_for("new").is_some());
    b.on_append(a.append_for("b").ok_or("no commit")?);
    assert_eq!(b.topology().witness.as_deref(), Some("new"));
    Ok(())
}
