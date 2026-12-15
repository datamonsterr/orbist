#![allow(dead_code)]

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

use orbist_fleet::{Link, Replica, Topology};
use orbist_store::Store;

static NEXT: AtomicU32 = AtomicU32::new(0);

/// Keep checkout leases out of the real home. Child processes inherit the
/// same directory through `ORBIST_CHECKOUT_LEASES`.
pub fn leases() -> &'static PathBuf {
    static DIRECTORY: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIRECTORY.get_or_init(|| {
        let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("checkout-leases-{}", std::process::id()));
        orbist_fleet::checkpoint::checkout::configure(directory.clone());
        directory
    })
}

pub fn scratch(name: &str) -> PathBuf {
    leases();
    let unique = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "orbist-fleet-{name}-{}-{unique}",
        std::process::id()
    ));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn topology(data: &[&str], witness: Option<&str>) -> Topology {
    Topology {
        data_voters: data.iter().map(ToString::to_string).collect(),
        witness: witness.map(ToString::to_string),
    }
}

pub fn replica(id: &str, topology: &Topology) -> Replica {
    let store = Store::open(&scratch(id).join("orbist.redb")).unwrap();
    Replica::open(id, store, topology.clone()).unwrap()
}

pub fn links(replicas: &[&Link]) -> Vec<Link> {
    replicas.iter().map(|link| (*link).clone()).collect()
}
