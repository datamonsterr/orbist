#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use orbist_domain::recovery::EffectOutcome;
use orbist_engine::execution::{
    Admission, ExternalService, Request, charges, commit, invoke, permit, policy_revision,
    record_usage, unresolved_usage,
};
use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_policy::{Operation, Permission};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use orbist_store::{Change, Record, Scope, Store, StoreError};
use tempfile::TempDir;

struct Provider {
    answers: bool,
}

impl ExternalService for Provider {
    fn invoke(&mut self, _: &str, _: &str) -> Option<String> {
        self.answers.then(|| "done".to_owned())
    }

    fn reconcile(&mut self, _: &str) -> (EffectOutcome, Option<String>) {
        (EffectOutcome::Uncertain, None)
    }
}

struct Killed<'a>(&'a mut Store);

impl Durable for Killed<'_> {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        Durable::records(self.0, scope)
    }

    fn record(&mut self, _: &[Change]) -> Result<(), ReplicaError> {
        Err(StoreError::Damaged("process died".into()).into())
    }
}

fn call(journal: &mut Store, home: &Coordinator, id: &str, answers: bool) {
    let action = "model.call";
    permit(journal, action, Permission::Allow).unwrap();
    let peer = home.identity().clone();
    let operation = Operation {
        actor: "worker".into(),
        project: "global".into(),
        task: "t".into(),
        attempt: "1".into(),
        step: id.into(),
        pin: peer.node_key.0.clone(),
        selection: "local".into(),
        action: action.into(),
        command_revision: 1,
        inputs: BTreeMap::new(),
        data_version: "1".into(),
        scope: id.into(),
        destination: "provider".into(),
        policy_revision: policy_revision(journal, action).unwrap(),
        config_revision: 1,
        secrets: BTreeMap::new(),
    };
    let request = Request {
        effect: id,
        operation: &operation,
        peer: &peer,
        now: 0,
    };
    let Ok(Admission::Invoke(committed)) = commit(journal, home, &request) else {
        panic!("refused");
    };
    let _outcome = invoke(journal, &mut Provider { answers }, committed);
}

#[test]
fn deduplicate_usage() {
    let directory = TempDir::new().unwrap();
    let path = directory.path();
    let identity = PeerIdentity {
        node_key: NodeKey("node-home".into()),
        tailnet_id: TailnetId("team".into()),
        device_name: "home".into(),
    };
    let home = Coordinator::restore(
        identity,
        ([100, 64, 0, 1], 4100).into(),
        Store::open(&path.join("orbist.redb")).unwrap(),
    )
    .unwrap();
    let ledger = path.join("journal.redb");
    let mut journal = Store::open(&ledger).unwrap();
    call(&mut journal, &home, "answered", true);
    call(&mut journal, &home, "lost", false);
    assert!(record_usage(&mut Killed(&mut journal), "pro", "answered", Some(7)).is_err());
    drop(journal);

    let mut journal = Store::open(&ledger).unwrap();
    for _ in 0..2 {
        record_usage(&mut journal, "pro", "answered", Some(7)).unwrap();
        record_usage(&mut journal, "pro", "lost", Some(9)).unwrap();
        record_usage(&mut journal, "pro", "never-called", Some(1)).unwrap();
    }
    assert_eq!(charges(&journal, "pro").unwrap(), ["answered"]);
    assert_eq!(
        unresolved_usage(&journal, "pro").unwrap(),
        ["lost", "never-called"]
    );

    call(&mut journal, &home, "unpriced", true);
    record_usage(&mut journal, "pro", "unpriced", None).unwrap();
    assert_eq!(
        unresolved_usage(&journal, "pro").unwrap(),
        ["lost", "never-called", "unpriced"]
    );
    record_usage(&mut journal, "pro", "unpriced", Some(2)).unwrap();
    assert_eq!(charges(&journal, "pro").unwrap(), ["answered", "unpriced"]);
    assert_eq!(
        unresolved_usage(&journal, "pro").unwrap(),
        ["lost", "never-called"]
    );
}
