use orbist_fleet::Coordinator;
use orbist_headless::access::Invite;
use orbist_protocol::{NodeKey, PeerIdentity, Role, TailnetId, Timestamp};
use orbist_store::{Scope, Store};

fn peer(name: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("key-{name}")),
        tailnet_id: TailnetId("workspace".into()),
        device_name: name.into(),
    }
}

#[test]
fn scoped_invite() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut home = Coordinator::restore(
        peer("home"),
        ([127, 0, 0, 1], 0).into(),
        Store::open(&tmp.path().join("home"))?,
    )?;
    let target = peer("worker");
    let issue = |home: &Coordinator| Invite::new(home, target.clone(), Role::Worker, Timestamp(10));
    let first = issue(&home)?;
    let phrase = first.phrase();
    let mut swapped = target.clone();
    swapped.node_key = NodeKey("other".into());
    assert!(
        first
            .confirm(
                &mut home,
                &swapped,
                Role::Worker,
                &phrase,
                true,
                Timestamp(1)
            )
            .is_err()
    );
    assert!(
        issue(&home)?
            .confirm(
                &mut home,
                &target,
                Role::Worker,
                &phrase,
                true,
                Timestamp(2)
            )
            .is_err()
    );
    for (role, approved, now) in [
        (Role::Standby, true, 3),
        (Role::Worker, false, 4),
        (Role::Worker, true, 10),
    ] {
        let pending = issue(&home)?;
        let phrase = pending.phrase();
        assert!(
            pending
                .confirm(&mut home, &target, role, &phrase, approved, Timestamp(now))
                .is_err()
        );
    }
    assert!(home.confirms(&target).is_err());
    assert_eq!(home.records(Scope::Credentials)?.len(), 0);
    let pending = issue(&home)?;
    let phrase = pending.phrase();
    let offer = pending.confirm(
        &mut home,
        &target,
        Role::Worker,
        &phrase,
        true,
        Timestamp(9),
    )?;
    assert_eq!(home.records(Scope::Credentials)?.len(), 1);
    assert_eq!(offer.device_name, target.device_name);
    assert_eq!(offer.role, Role::Worker);
    assert_eq!(offer.expires_at, Timestamp(10));
    Ok(())
}
