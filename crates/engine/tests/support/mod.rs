use std::{fs, path::PathBuf};

use orbist_fleet::Coordinator;
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use orbist_store::{Store, StoreError};

pub fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("orbist-engine-{}-{name}", std::process::id()));
    let _absent = fs::remove_dir_all(&path).is_ok();
    fs::create_dir_all(&path).unwrap();
    path
}

fn unlocked(path: &std::path::Path) -> Store {
    loop {
        match Store::open(&path.join("orbist.redb")) {
            Err(StoreError::Locked) => std::thread::yield_now(),
            opened => return opened.unwrap(),
        }
    }
}

pub fn home(path: &std::path::Path) -> Coordinator {
    let identity = PeerIdentity {
        node_key: NodeKey("node-home".into()),
        tailnet_id: TailnetId("team".into()),
        device_name: "home".into(),
    };
    Coordinator::restore(identity, ([100, 64, 0, 1], 4100).into(), unlocked(path)).unwrap()
}
