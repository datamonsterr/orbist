#![allow(clippy::unwrap_used)]
use orbist_fleet::Coordinator;
use orbist_headless::system1::settings;
use orbist_protocol::{LocalReply, LocalRequest, NodeKey, PeerIdentity, TailnetId};
use orbist_system1::{Overrides, Scope, Target};
#[test]
fn reject_stale_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let mut home = Coordinator::restore(
        PeerIdentity {
            node_key: NodeKey("home-key".into()),
            device_name: "desk".into(),
            tailnet_id: TailnetId("local".into()),
        },
        "127.0.0.1:1".parse().unwrap(),
        orbist_store::Store::open(&tmp.path().join("db")).unwrap(),
    )
    .unwrap();
    let scope = Scope::Computer {
        machine: "desk".into(),
    };
    let edit = |revision, chain| LocalRequest::EditSystem1 {
        scope: scope.clone(),
        revision,
        computer_revision: revision,
        overrides: Overrides {
            terse: Some(true),
            chain,
            ..Overrides::default()
        },
    };
    let first = settings(&mut home, &edit(0, None));
    assert!(
        matches!(&first,LocalReply::System1(s) if s.revision==1 && s.applied_revision==1 && s.effective.terse)
    );
    assert!(
        matches!(settings(&mut home, &edit(0,None)),LocalReply::System1Conflict(s) if s.revision==1)
    );
    for chain in [
        vec![Target::CheapestSlotted, Target::CheapestSlotted],
        vec![Target::CheapestSlotted, Target::CloudflareClef],
    ] {
        assert!(matches!(
            settings(&mut home, &edit(1, Some(chain))),
            LocalReply::Refused { .. }
        ));
    }
    assert_eq!(
        settings(&mut home, &LocalRequest::ReadSystem1 { scope }),
        first
    );
}
