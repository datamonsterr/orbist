use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use orbist_fleet::{Durable, HomeMove, MoveError, Project, ReplicaError};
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

    fn records_with_prefix(&self, scope: Scope, prefix: &str) -> Result<Vec<Record>, ReplicaError> {
        orbist_trace::skip!(
            "<Staged < S > as Durable>::records_with_prefix is a storage helper and its caller records the resulting transition"
        );
        let mut records = self.inner.records_with_prefix(scope, prefix)?;
        for change in self.batch.held().iter().flatten() {
            let key = match change {
                Change::Put(record) => &record.key,
                Change::Delete { key, .. } => key,
            };
            if key.starts_with(prefix) {
                overlay(&mut records, scope, change);
            }
        }
        records.sort_by(|left, right| left.key.cmp(&right.key));
        Ok(records)
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        if let Some(held) = self.batch.held().as_mut() {
            held.extend_from_slice(changes);
            return Ok(());
        }
        self.inner.record(changes)
    }

    fn export(&self, scopes: &[Scope]) -> Result<orbist_store::Export, ReplicaError> {
        orbist_trace::skip!("Staged::export delegates to the underlying store");
        self.inner.export(scopes)
    }

    fn retain(
        &mut self,
        scope: Scope,
        older_than: u64,
        confirmation: orbist_store::Confirmation<'_>,
    ) -> Result<usize, ReplicaError> {
        orbist_trace::skip!("Staged::retain delegates to the underlying store");
        self.inner.retain(scope, older_than, confirmation)
    }

    fn reset(
        &mut self,
        scopes: &[Scope],
        confirmation: orbist_store::Confirmation<'_>,
    ) -> Result<(), ReplicaError> {
        orbist_trace::skip!("Staged::reset delegates to the underlying store");
        self.inner.reset(scopes, confirmation)
    }

    fn confirms_authority(&self, term: u64) -> bool {
        orbist_trace::skip!("Staged writes cannot confer publication authority");
        self.inner.confirms_authority(term)
    }

    fn copy_status(&self) -> (Option<u64>, bool) {
        orbist_trace::skip!("Read-only replica status for the fleet view");
        self.inner.copy_status()
    }

    fn standby_status(&self) -> Option<orbist_protocol::fleet::StandbyView> {
        orbist_trace::skip!("Read-only standby status forwarded through staged storage");
        self.inner.standby_status()
    }

    fn authority(&self) -> Option<u64> {
        self.inner.authority()
    }

    fn redirect(&self) -> String {
        orbist_trace::skip!("Read-only successor redirect forwarded through staged storage");
        self.inner.redirect()
    }

    fn start_home_move(
        &mut self,
        id: &str,
        source: &str,
        target: &str,
        projects: &[Project],
        now: u64,
    ) -> Result<HomeMove, MoveError> {
        orbist_trace::skip!("Forwards home move start to the underlying replicated store");
        self.inner
            .start_home_move(id, source, target, projects, now)
    }

    fn advance_home_move(
        &mut self,
        id: &str,
        projects: &[Project],
        now: u64,
    ) -> Result<HomeMove, MoveError> {
        orbist_trace::skip!("Forwards home move advancement to the underlying replicated store");
        self.inner.advance_home_move(id, projects, now)
    }

    fn cancel_home_move(&mut self, id: &str) -> Result<(), MoveError> {
        orbist_trace::skip!("Forwards home move cancellation to the underlying replicated store");
        self.inner.cancel_home_move(id)
    }

    fn manual_takeover(&mut self, confirmed: bool) -> Result<u64, ReplicaError> {
        orbist_trace::skip!("Forwards manual takeover to the underlying replicated store");
        self.inner.manual_takeover(confirmed)
    }

    fn planned_takeover(&mut self, target: &str) -> Result<(), ReplicaError> {
        orbist_trace::skip!("Forwards planned takeover to the underlying replicated store");
        self.inner.planned_takeover(target)
    }

    fn appoint_standby(&mut self, node: &str) -> Result<(), ReplicaError> {
        orbist_trace::skip!("Forwards standby appointment to the underlying replicated store");
        self.inner.appoint_standby(node)
    }

    fn appoint_witness(&mut self, node: &str) -> Result<(), ReplicaError> {
        orbist_trace::skip!("Forwards witness appointment to the underlying replicated store");
        self.inner.appoint_witness(node)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct CountingStore {
        records_calls: AtomicUsize,
        prefix_calls: AtomicUsize,
        items: Vec<Record>,
    }

    impl CountingStore {
        fn new(items: Vec<Record>) -> Self {
            Self {
                records_calls: AtomicUsize::new(0),
                prefix_calls: AtomicUsize::new(0),
                items,
            }
        }
    }

    impl Durable for CountingStore {
        fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
            self.records_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .items
                .iter()
                .filter(|record| record.scope == scope)
                .cloned()
                .collect())
        }

        fn records_with_prefix(
            &self,
            scope: Scope,
            prefix: &str,
        ) -> Result<Vec<Record>, ReplicaError> {
            self.prefix_calls.fetch_add(1, Ordering::SeqCst);
            let mut matched: Vec<Record> = self
                .items
                .iter()
                .filter(|record| record.scope == scope && record.key.starts_with(prefix))
                .cloned()
                .collect();
            matched.sort_by(|left, right| left.key.cmp(&right.key));
            Ok(matched)
        }

        fn record(&mut self, _changes: &[Change]) -> Result<(), ReplicaError> {
            Ok(())
        }
    }

    #[test]
    fn staged_prefix_scan_overlays_puts_deletes_and_preserves_order_without_full_records() {
        let base = CountingStore::new(vec![
            Record {
                scope: Scope::Engine,
                key: "turn/a/02".to_owned(),
                updated_at: 0,
                value: serde_json::json!("old-2"),
            },
            Record {
                scope: Scope::Engine,
                key: "turn/a/03".to_owned(),
                updated_at: 0,
                value: serde_json::json!("delete-me"),
            },
            Record {
                scope: Scope::Engine,
                key: "turn/b/01".to_owned(),
                updated_at: 0,
                value: serde_json::json!("other-prefix"),
            },
            Record {
                scope: Scope::Devices,
                key: "turn/a/01".to_owned(),
                updated_at: 0,
                value: serde_json::json!("other-scope"),
            },
        ]);
        let mut staged = Staged::new(base);
        let batch = staged.batch();
        batch.begin();
        staged
            .record(&[
                Change::Put(Record {
                    scope: Scope::Engine,
                    key: "turn/a/02".to_owned(),
                    updated_at: 1,
                    value: serde_json::json!("new-2"),
                }),
                Change::Put(Record {
                    scope: Scope::Engine,
                    key: "turn/a/01".to_owned(),
                    updated_at: 1,
                    value: serde_json::json!("new-1"),
                }),
                Change::Delete {
                    scope: Scope::Engine,
                    key: "turn/a/03".to_owned(),
                },
                Change::Put(Record {
                    scope: Scope::Devices,
                    key: "turn/a/99".to_owned(),
                    updated_at: 1,
                    value: serde_json::json!("wrong-scope"),
                }),
                Change::Put(Record {
                    scope: Scope::Engine,
                    key: "turn/c/01".to_owned(),
                    updated_at: 1,
                    value: serde_json::json!("wrong-prefix"),
                }),
            ])
            .unwrap();

        let got = staged
            .records_with_prefix(Scope::Engine, "turn/a/")
            .unwrap();
        let pairs: Vec<(&str, &str)> = got
            .iter()
            .map(|record| (record.key.as_str(), record.value.as_str().unwrap()))
            .collect();
        assert_eq!(pairs, vec![("turn/a/01", "new-1"), ("turn/a/02", "new-2")]);
        assert_eq!(staged.inner.records_calls.load(Ordering::SeqCst), 0);
        assert_eq!(staged.inner.prefix_calls.load(Ordering::SeqCst), 1);
    }
}
