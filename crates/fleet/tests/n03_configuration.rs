#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;

use common::scratch;
use orbist_fleet::{
    Applied, ApplyError, Durable, Installer, ReplicaError, applied_settings, apply_setting,
};
use orbist_store::{Change, Record, Scope, Store};

#[derive(Default)]
struct Machine {
    installed: BTreeMap<String, String>,
    installs: u32,
    broken: bool,
}

impl Installer for Machine {
    fn installed(&self, name: &str) -> Option<String> {
        self.installed.get(name).cloned()
    }

    fn install(&mut self, name: &str, value: &str) {
        self.installs += 1;
        if !self.broken {
            self.installed.insert(name.to_owned(), value.to_owned());
        }
    }
}

struct DiesOnCommit<'a>(&'a mut Store);

impl Durable for DiesOnCommit<'_> {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        Ok(self.0.records(scope)?)
    }

    fn record(&mut self, _: &[Change]) -> Result<(), ReplicaError> {
        Err(ReplicaError::Unreplicated)
    }
}

fn wanted(revision: u64, value: &str) -> Applied {
    Applied {
        name: "tool".into(),
        revision,
        value: value.into(),
    }
}

#[test]
fn recover_apply_commit() {
    let path = scratch("apply").join("orbist.redb");
    let mut store = Store::open(&path).unwrap();
    let mut machine = Machine {
        broken: true,
        ..Machine::default()
    };
    assert!(matches!(
        apply_setting(&mut store, &mut machine, &wanted(1, "v1")),
        Err(ApplyError::Unverified)
    ));
    assert_eq!(applied_settings(&store).unwrap(), []);

    machine.broken = false;
    assert!(matches!(
        apply_setting(
            &mut DiesOnCommit(&mut store),
            &mut machine,
            &wanted(1, "v1")
        ),
        Err(ApplyError::Journal(_))
    ));
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(applied_settings(&store).unwrap(), []);

    for _ in 0..2 {
        assert_eq!(
            apply_setting(&mut store, &mut machine, &wanted(1, "v1")).unwrap(),
            wanted(1, "v1")
        );
    }
    assert_eq!(machine.installs, 2);
    apply_setting(&mut store, &mut machine, &wanted(3, "v3")).unwrap();
    assert_eq!(
        apply_setting(&mut store, &mut machine, &wanted(2, "v2")).unwrap(),
        wanted(3, "v3")
    );
    assert_eq!(applied_settings(&store).unwrap(), [wanted(3, "v3")]);
    assert_eq!(machine.installed("tool").as_deref(), Some("v3"));
}
