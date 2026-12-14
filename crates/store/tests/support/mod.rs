use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use orbist_store::{Change, Record, Scope, Store, StoreError};

pub const HEALTHY: u8 = 0;
pub const DIE_BEFORE_COMMIT: u8 = 1;
pub const DIE_BEFORE_ACKNOWLEDGMENT: u8 = 2;

pub struct Flaky {
    store: Store,
    fault: Arc<AtomicU8>,
}

impl Durable for Flaky {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        Ok(self.store.records(scope)?)
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        let fault = self.fault.load(Ordering::SeqCst);
        if fault != DIE_BEFORE_COMMIT {
            self.store.apply(changes)?;
        }
        match fault {
            HEALTHY => Ok(()),
            _ => Err(StoreError::Damaged("process died".into()).into()),
        }
    }
}

pub fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("orbist-store-{}-{name}", std::process::id()));
    let _absent = fs::remove_dir_all(&path).is_ok();
    fs::create_dir_all(&path).unwrap();
    path
}

pub fn boot(path: &Path) -> (Coordinator, Arc<AtomicU8>) {
    let fault = Arc::new(AtomicU8::new(HEALTHY));
    let journal = Flaky {
        store: Store::open(&path.join("orbist.redb")).unwrap(),
        fault: Arc::clone(&fault),
    };
    let identity = PeerIdentity {
        node_key: NodeKey("node-home".into()),
        tailnet_id: TailnetId("team".into()),
        device_name: "home".into(),
    };
    let home = Coordinator::restore(identity, ([100, 64, 0, 1], 4100).into(), journal).unwrap();
    (home, fault)
}
