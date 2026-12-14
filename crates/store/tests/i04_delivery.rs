#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use orbist_domain::recovery::EffectOutcome;
use orbist_engine::{
    execution::{
        Authentication, ExternalService, ForgeHost, ForgeMethod, Request, Scrubber, connect_forge,
        permit, policy_revision, publish,
    },
    work::grant,
};
use orbist_fleet::Coordinator;
use orbist_policy::{Operation, Permission};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use orbist_store::Store;
use tempfile::TempDir;

struct Login;

impl ForgeHost for Login {
    fn authenticate(&mut self, _: ForgeMethod) -> Authentication {
        Authentication::Identity("octo".to_owned())
    }
}

#[derive(Default)]
struct Forge(u32);

impl ExternalService for Forge {
    fn invoke(&mut self, _: &str, _: &str) -> Option<String> {
        self.0 += 1;
        Some("merged".to_owned())
    }

    fn reconcile(&mut self, _: &str) -> (EffectOutcome, Option<String>) {
        (EffectOutcome::Uncertain, None)
    }
}

fn deliver(journal: &mut Store, home: &Coordinator, forge: &mut Forge) -> String {
    let peer = home.identity().clone();
    let operation = Operation {
        actor: "home".into(),
        project: "app".into(),
        task: "app".into(),
        attempt: "1".into(),
        step: "merge".into(),
        pin: peer.node_key.0.clone(),
        selection: "octo".into(),
        action: "merge".into(),
        command_revision: 1,
        inputs: BTreeMap::new(),
        data_version: "1".into(),
        scope: "merge".into(),
        destination: "forge".into(),
        policy_revision: policy_revision(journal, "merge").unwrap(),
        config_revision: 1,
        secrets: BTreeMap::new(),
    };
    let request = Request {
        effect: "merge",
        operation: &operation,
        peer: &peer,
        now: 0,
    };
    publish(journal, home, forge, &request).unwrap()
}

#[test]
fn replay_confirmed_delivery() {
    let directory = TempDir::new().unwrap();
    let path = directory.path();
    let identity = PeerIdentity {
        node_key: NodeKey("node-home".into()),
        tailnet_id: TailnetId("team".into()),
        device_name: "home".into(),
    };
    let restore = || {
        Coordinator::restore(
            identity.clone(),
            ([100, 64, 0, 1], 4100).into(),
            Store::open(&path.join("orbist.redb")).unwrap(),
        )
        .unwrap()
    };
    let ledger = path.join("journal.redb");
    let mut forge = Forge::default();

    {
        let mut home = restore();
        grant(&mut home, "app", "merge").unwrap();
        let mut journal = Store::open(&ledger).unwrap();
        permit(&mut journal, "merge", Permission::Allow).unwrap();
        let scrubber = Scrubber::new([]).unwrap();
        connect_forge(&mut journal, &mut Login, &scrubber, ForgeMethod::Cli).unwrap();
        assert_eq!(deliver(&mut journal, &home, &mut forge), "merged");
    }

    let home = restore();
    let mut journal = Store::open(&ledger).unwrap();
    assert_eq!(deliver(&mut journal, &home, &mut forge), "merged");
    assert_eq!(forge.0, 1);
}
