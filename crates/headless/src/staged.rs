use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use orbist_fleet::{Durable, ReplicaError};
use orbist_store::{Change, Record, Scope};

#[derive(Clone, Default)]
pub(crate) struct Batch(Arc<Mutex<Option<Vec<Change>>>>);

impl Batch {
    fn held(&self) -> MutexGuard<'_, Option<Vec<Change>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn begin(&self) {
        *self.held() = Some(Vec::new());
    }

    pub(crate) fn take(&self) -> Vec<Change> {
        self.held().take().unwrap_or_default()
    }
}

pub(crate) struct Staged<S> {
    inner: S,
    batch: Batch,
}

impl<S> Staged<S> {
    pub(crate) fn new(inner: S) -> Self {
        Self {
            inner,
            batch: Batch::default(),
        }
    }

    pub(crate) fn batch(&self) -> Batch {
        self.batch.clone()
    }
}

fn overlay(records: &mut Vec<Record>, scope: Scope, change: &Change) {
    let (changed, key, record) = match change {
        Change::Put(record) => (record.scope, &record.key, Some(record)),
        Change::Delete { scope, key } => (*scope, key, None),
    };
    if changed != scope {
        return;
    }
    records.retain(|held| held.key != *key);
    records.extend(record.cloned());
}

impl<S: Durable> Durable for Staged<S> {
    fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
        orbist_trace::skip!(
            "<Staged < S > as Durable>::lookup is a storage helper and its caller records the resulting transition"
        );
        if let Some(held) = self.batch.held().as_ref() {
            for change in held.iter().rev() {
                match change {
                    Change::Put(record) if record.scope == scope && record.key == key => {
                        return Ok(Some(record.clone()));
                    }
                    Change::Delete { scope: s, key: k } if *s == scope && k == key => {
                        return Ok(None);
                    }
                    _ => {}
                }
            }
        }
        self.inner.lookup(scope, key)
    }

    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        let mut records = self.inner.records(scope)?;
        for change in self.batch.held().iter().flatten() {
            overlay(&mut records, scope, change);
        }
        Ok(records)
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        if let Some(held) = self.batch.held().as_mut() {
            held.extend_from_slice(changes);
            return Ok(());
        }
        self.inner.record(changes)
    }

    fn confirms_authority(&self, term: u64) -> bool {
        orbist_trace::skip!("Staged writes cannot confer publication authority");
        self.inner.confirms_authority(term)
    }

    fn copy_status(&self) -> (Option<u64>, bool) {
        orbist_trace::skip!("Read-only replica status for the fleet view");
        self.inner.copy_status()
    }

    fn authority(&self) -> Option<u64> {
        self.inner.authority()
    }
}
