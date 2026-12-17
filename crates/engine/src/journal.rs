use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_store::{Change, Record, Scope};
use serde::{Serialize, de::DeserializeOwned};

pub(crate) fn put<V: Serialize>(key: String, value: &V) -> Result<Change, ReplicaError> {
    Ok(Change::Put(Record {
        scope: Scope::Engine,
        key,
        updated_at: 0,
        value: serde_json::to_value(value)?,
    }))
}

pub(crate) fn delete(key: String) -> Change {
    Change::Delete {
        scope: Scope::Engine,
        key,
    }
}

pub(crate) fn get<V: DeserializeOwned>(
    home: &Coordinator,
    key: &str,
) -> Result<Option<V>, ReplicaError> {
    orbist_trace::skip!("Read-only engine journal point lookup");
    home.lookup(Scope::Engine, key)?
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .transpose()
}

pub(crate) fn list<V: DeserializeOwned>(
    home: &Coordinator,
    prefix: &str,
) -> Result<Vec<V>, ReplicaError> {
    orbist_trace::skip!("Read-only engine journal prefix list");
    let mut records = home.records_with_prefix(Scope::Engine, prefix)?;
    records.sort_by(|left, right| left.key.cmp(&right.key));
    records
        .into_iter()
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .collect()
}

pub(crate) fn entries<V: DeserializeOwned>(
    home: &Coordinator,
    prefix: &str,
) -> Result<Vec<(String, V)>, ReplicaError> {
    orbist_trace::skip!("Read-only engine journal prefix entries");
    home.records_with_prefix(Scope::Engine, prefix)?
        .into_iter()
        .map(|record| Ok((record.key, serde_json::from_value(record.value)?)))
        .collect()
}

pub(crate) fn keys(home: &Coordinator, prefix: &str) -> Result<Vec<String>, ReplicaError> {
    orbist_trace::skip!("Read-only engine journal prefix keys");
    Ok(home
        .records_with_prefix(Scope::Engine, prefix)?
        .into_iter()
        .map(|record| record.key)
        .collect())
}

pub(crate) fn read<V: DeserializeOwned>(
    journal: &impl Durable,
    key: &str,
) -> Result<Option<V>, ReplicaError> {
    orbist_trace::skip!("Read-only durable journal point lookup");
    journal
        .lookup(Scope::Engine, key)?
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .transpose()
}

pub(crate) fn scan<V: DeserializeOwned>(
    journal: &impl Durable,
    prefix: &str,
) -> Result<Vec<V>, ReplicaError> {
    orbist_trace::skip!("Read-only durable journal prefix scan");
    journal
        .records_with_prefix(Scope::Engine, prefix)?
        .into_iter()
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .collect()
}

pub(crate) fn held_key(subject: &str) -> String {
    format!("held/{subject}")
}

pub(crate) fn entries_in<V: DeserializeOwned>(
    journal: &impl Durable,
    prefix: &str,
) -> Result<Vec<(String, V)>, ReplicaError> {
    orbist_trace::skip!("Read-only durable journal prefix entries");
    journal
        .records_with_prefix(Scope::Engine, prefix)?
        .into_iter()
        .map(|record| Ok((record.key, serde_json::from_value(record.value)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct ScopedOnly {
        records_calls: AtomicUsize,
        lookup_calls: AtomicUsize,
        prefix_calls: AtomicUsize,
        items: Vec<Record>,
    }

    impl ScopedOnly {
        fn new(items: Vec<Record>) -> Self {
            Self {
                records_calls: AtomicUsize::new(0),
                lookup_calls: AtomicUsize::new(0),
                prefix_calls: AtomicUsize::new(0),
                items,
            }
        }
    }

    impl Durable for ScopedOnly {
        fn records(&self, _scope: Scope) -> Result<Vec<Record>, ReplicaError> {
            self.records_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.items.clone())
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

        fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
            self.lookup_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .items
                .iter()
                .find(|record| record.scope == scope && record.key == key)
                .cloned())
        }

        fn record(&mut self, _changes: &[Change]) -> Result<(), ReplicaError> {
            Ok(())
        }
    }

    #[test]
    fn read_uses_lookup_without_enumerating_records() {
        let store = ScopedOnly::new(vec![
            Record {
                scope: Scope::Engine,
                key: "a".to_owned(),
                updated_at: 0,
                value: serde_json::json!(1_u64),
            },
            Record {
                scope: Scope::Engine,
                key: "b".to_owned(),
                updated_at: 0,
                value: serde_json::json!(2_u64),
            },
        ]);
        let got: Option<u64> = read(&store, "b").unwrap();
        assert_eq!(got, Some(2));
        assert_eq!(store.lookup_calls.load(Ordering::SeqCst), 1);
        assert_eq!(store.records_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn scan_and_entries_in_use_prefix_without_enumerating_records() {
        let store = ScopedOnly::new(vec![
            Record {
                scope: Scope::Engine,
                key: "turn/a/2".to_owned(),
                updated_at: 0,
                value: serde_json::json!(20_u64),
            },
            Record {
                scope: Scope::Engine,
                key: "turn/a/1".to_owned(),
                updated_at: 0,
                value: serde_json::json!(10_u64),
            },
            Record {
                scope: Scope::Engine,
                key: "turn/b/1".to_owned(),
                updated_at: 0,
                value: serde_json::json!(30_u64),
            },
        ]);
        let scanned: Vec<u64> = scan(&store, "turn/a/").unwrap();
        assert_eq!(scanned, vec![10, 20]);
        let pairs: Vec<(String, u64)> = entries_in(&store, "turn/a/").unwrap();
        assert_eq!(
            pairs,
            vec![("turn/a/1".to_owned(), 10), ("turn/a/2".to_owned(), 20)]
        );
        assert_eq!(store.prefix_calls.load(Ordering::SeqCst), 2);
        assert_eq!(store.records_calls.load(Ordering::SeqCst), 0);
    }
}
