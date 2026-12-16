use orbist_store::{Change, Record, Scope, Store};
use serde::{Serialize, de::DeserializeOwned};

use crate::{Follower, Link, ReplicaError};

pub trait Durable: Send {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError>;

    fn records_with_prefix(&self, scope: Scope, prefix: &str) -> Result<Vec<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only default prefix scan");
        Ok(self
            .records(scope)?
            .into_iter()
            .filter(|record| record.key.starts_with(prefix))
            .collect())
    }

    fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only default store lookup");
        Ok(self
            .records(scope)?
            .into_iter()
            .find(|record| record.key == key))
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError>;

    fn confirms_authority(&self, term: u64) -> bool {
        orbist_trace::skip!("Read-only publication check for non-replicated storage");
        self.authority() == Some(term)
    }

    fn copy_status(&self) -> (Option<u64>, bool) {
        orbist_trace::skip!("Read-only replica status for the fleet view");
        (None, false)
    }

    fn authority(&self) -> Option<u64> {
        Some(0)
    }
}

impl Durable for Store {
    fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only store lookup");
        Ok(Store::lookup(self, scope, key)?)
    }

    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        Ok(Store::records(self, scope)?)
    }

    fn records_with_prefix(&self, scope: Scope, prefix: &str) -> Result<Vec<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only store prefix scan");
        Ok(Store::records_with_prefix(self, scope, prefix)?)
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        Ok(self.apply(changes)?)
    }
}

pub struct Replicated<F = Link> {
    home: Link,
    peers: Vec<F>,
}

impl<F> Replicated<F> {
    #[must_use]
    pub fn new(home: Link, peers: Vec<F>) -> Self {
        Self { home, peers }
    }
}

impl<F: Follower> Replicated<F> {
    pub fn hand_off(&mut self, target: &mut impl Follower) -> Result<(), ReplicaError> {
        self.home.lock().hand_off(target)
    }
}

impl<F: Follower + Send> Durable for Replicated<F> {
    fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only replicated store lookup");
        self.home.lock().lookup(scope, key)
    }

    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        self.home.lock().records(scope)
    }

    fn records_with_prefix(&self, scope: Scope, prefix: &str) -> Result<Vec<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only replicated store prefix scan");
        self.home.lock().records_with_prefix(scope, prefix)
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        self.home.lock().submit(changes, &mut self.peers)
    }

    fn copy_status(&self) -> (Option<u64>, bool) {
        orbist_trace::skip!("Read-only replica status for the fleet view");
        self.home.lock().copy_status()
    }

    fn confirms_authority(&self, term: u64) -> bool {
        orbist_trace::skip!(
            "Reads the confirmation the replication heartbeat keeps without calling peers"
        );
        self.home.lock().confirms(term)
    }

    fn authority(&self) -> Option<u64> {
        self.home.lock().authority()
    }
}

pub(crate) fn put<V: Serialize>(
    scope: Scope,
    key: &str,
    value: &V,
    updated_at: u64,
) -> Result<Change, ReplicaError> {
    Ok(Change::Put(Record {
        scope,
        key: key.to_owned(),
        updated_at,
        value: serde_json::to_value(value)?,
    }))
}

pub(crate) fn find<V: DeserializeOwned>(
    source: &(impl Durable + ?Sized),
    scope: Scope,
    key: &str,
) -> Result<Option<V>, ReplicaError> {
    orbist_trace::skip!("Read-only typed record lookup");
    source
        .lookup(scope, key)?
        .map(|record| serde_json::from_value(record.value))
        .transpose()
        .map_err(Into::into)
}
