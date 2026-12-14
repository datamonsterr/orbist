#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;

use common::scratch;
use orbist_fleet::{Cleanup, Identity, Job, Processes, cleanup_jobs, register_job};
use orbist_store::Store;

#[derive(Default)]
struct Table {
    running: BTreeMap<u32, Identity>,
    terminated: Vec<u32>,
}

impl Processes for Table {
    fn identity(&self, pid: u32) -> Option<Identity> {
        self.running.get(&pid).cloned()
    }

    fn terminate(&mut self, pid: u32) -> bool {
        self.terminated.push(pid);
        self.running.remove(&pid).is_some()
    }
}

fn identity(started: u64, command: &str) -> Identity {
    Identity {
        started,
        command: command.to_owned(),
    }
}

fn job(pid: u32, scope: &str) -> Job {
    Job {
        pid,
        identity: identity(10, "cargo test"),
        scope: scope.to_owned(),
    }
}

#[test]
fn cleanup_registered_jobs() {
    let path = scratch("jobs").join("orbist.redb");
    let mut journal = Store::open(&path).unwrap();
    for registered in [job(1, "t"), job(2, "t"), job(3, "t"), job(4, "other")] {
        register_job(&mut journal, &registered).unwrap();
    }
    drop(journal);

    let mut journal = Store::open(&path).unwrap();
    let mut table = Table::default();
    table.running.insert(1, identity(10, "cargo test"));
    table.running.insert(2, identity(99, "cargo test"));
    table.running.insert(4, identity(10, "cargo test"));
    table.running.insert(5, identity(10, "cargo test"));
    let cleaned = cleanup_jobs(&mut journal, &mut table, "t").unwrap();
    assert_eq!(
        cleaned,
        Cleanup {
            terminated: vec![1],
            unresolved: vec![2],
        }
    );
    assert_eq!(table.terminated, [1]);
    assert_eq!(table.running.keys().collect::<Vec<_>>(), [&2, &4, &5]);

    let again = cleanup_jobs(&mut journal, &mut table, "t").unwrap();
    assert_eq!(
        again,
        Cleanup {
            terminated: Vec::new(),
            unresolved: vec![2],
        }
    );
    assert_eq!(table.terminated, [1]);
}
