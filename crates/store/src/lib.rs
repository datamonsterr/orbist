mod corpus;
mod migration;
mod records;

use std::{
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
};

pub use corpus::{Corpus, DiagnosticEvent, EventKind};
pub use records::{Change, Export, Record, Scope};
use redb::{Database, ReadableDatabase};

pub type Migration = fn(Vec<Record>) -> Result<Vec<Record>, String>;

pub const CURRENT_SCHEMA: u64 = 2;

pub const MIGRATIONS: &[Migration] = &[migrate_v1_to_v2];

#[allow(clippy::unnecessary_wraps)]
fn migrate_v1_to_v2(rows: Vec<Record>) -> Result<Vec<Record>, String> {
    orbist_trace::event!(
        "store.migrate",
        "from": 1_u64,
        "to": 2_u64,
        "records": rows.len()
    );
    let mut upgraded = Vec::with_capacity(rows.len());
    for mut record in rows {
        if record.scope == Scope::Engine
            && let Some(object) = record.value.as_object_mut()
        {
            if !object.contains_key("tool")
                && let Some(tool) = object.remove("tool_version")
            {
                object.insert("tool".to_owned(), tool);
            }
            if !object.contains_key("worktree")
                && let Some(worktree) = object.remove("worktree_ref")
            {
                object.insert("worktree".to_owned(), worktree);
            }
            if !object.contains_key("credential")
                && let Some(credential) = object.remove("credential_ref")
            {
                object.insert("credential".to_owned(), credential);
            }
        }
        upgraded.push(record);
    }
    Ok(upgraded)
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the store is in use by another process")]
    Locked,
    #[error(
        "store schema {found} is newer than the supported schema {supported}. Open with a compatible Orbist version"
    )]
    Newer { found: u64, supported: u64 },
    #[error("migration from schema {from} to {to} failed and can be retried: {reason}")]
    Migration { from: u64, to: u64, reason: String },
    #[error("destructive action was not confirmed")]
    Unconfirmed,
    #[error("the store is damaged: {0}. Check a known-good backup")]
    Damaged(String),
    #[error("store I/O error: {0}. Check disk space, quotas and permissions before retrying")]
    Io(#[from] io::Error),
    #[error(
        "store database error: {0}. Check disk space and permissions or recover from a known-good backup"
    )]
    Database(#[source] Box<redb::Error>),
}

impl StoreError {
    pub(crate) fn database(error: impl Into<redb::Error>) -> Self {
        Self::Database(Box::new(error.into()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirmation<'a> {
    Reset(&'a [Scope]),
    Retain(Scope, u64),
    Missing,
}

#[derive(Debug)]
pub struct Store {
    database: Database,
    migrations: &'static [Migration],
    _lease: Lease,
}

#[derive(Debug)]
struct Lease(File);

impl Drop for Lease {
    fn drop(&mut self) {
        if let Err(error) = self.0.unlock() {
            eprintln!("cannot release the store: {error}");
        }
    }
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        Self::open_with(path, MIGRATIONS)
    }

    pub fn open_with(path: &Path, migrations: &'static [Migration]) -> Result<Self, StoreError> {
        let lease = acquire(&sibling(path, "lock"))?;
        let staging = sibling(path, "migrating");
        remove_if_present(&staging)?;
        migration::prepare(path, &staging, migrations)?;
        Ok(Self {
            database: Database::open(path).map_err(StoreError::database)?,
            migrations,
            _lease: lease,
        })
    }

    pub fn apply(&self, changes: &[Change]) -> Result<(), StoreError> {
        let transaction = self.database.begin_write().map_err(StoreError::database)?;
        records::apply(&transaction, changes)?;
        transaction.commit().map_err(StoreError::database)
    }

    pub fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, StoreError> {
        orbist_trace::skip!(
            "Store::lookup is a storage helper and its caller records the resulting transition"
        );
        let transaction = self.database.begin_read().map_err(StoreError::database)?;
        records::lookup(&transaction, scope, key)
    }

    pub fn records(&self, scope: Scope) -> Result<Vec<Record>, StoreError> {
        let transaction = self.database.begin_read().map_err(StoreError::database)?;
        records::read(&transaction, scope)
    }

    pub fn records_with_prefix(
        &self,
        scope: Scope,
        prefix: &str,
    ) -> Result<Vec<Record>, StoreError> {
        orbist_trace::skip!(
            "Store::records_with_prefix is a storage helper and its caller records the resulting transition"
        );
        let transaction = self.database.begin_read().map_err(StoreError::database)?;
        records::read_prefix(&transaction, scope, prefix)
    }

    pub fn export(&self, scopes: &[Scope]) -> Result<Export, StoreError> {
        let transaction = self.database.begin_read().map_err(StoreError::database)?;
        let mut records = Vec::new();
        for scope in scopes {
            records.extend(records::read(&transaction, *scope)?);
        }
        Ok(Export {
            schema: migration::supported(self.migrations),
            records,
        })
    }

    pub fn import(&self, export: Export) -> Result<(), StoreError> {
        let records = migration::upgrade(export.records, export.schema, self.migrations)?;
        let changes: Vec<Change> = records.into_iter().map(Change::Put).collect();
        self.apply(&changes)
    }

    pub fn retain(
        &self,
        scope: Scope,
        older_than: u64,
        confirmation: Confirmation<'_>,
    ) -> Result<usize, StoreError> {
        if confirmation != Confirmation::Retain(scope, older_than) {
            return Err(StoreError::Unconfirmed);
        }
        let expired: Vec<Change> = self
            .records(scope)?
            .into_iter()
            .filter(|record| record.updated_at < older_than)
            .map(|record| Change::Delete {
                scope,
                key: record.key,
            })
            .collect();
        self.apply(&expired)?;
        Ok(expired.len())
    }

    pub fn reset(
        &self,
        scopes: &[Scope],
        confirmation: Confirmation<'_>,
    ) -> Result<(), StoreError> {
        if confirmation != Confirmation::Reset(scopes) {
            return Err(StoreError::Unconfirmed);
        }
        let mut changes = Vec::new();
        for scope in scopes {
            for record in self.records(*scope)? {
                changes.push(Change::Delete {
                    scope: *scope,
                    key: record.key,
                });
            }
        }
        self.apply(&changes)
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(suffix);
    PathBuf::from(name)
}

fn acquire(path: &Path) -> Result<Lease, StoreError> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Lease(file)),
        Err(TryLockError::WouldBlock) => Err(StoreError::Locked),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

fn remove_if_present(path: &Path) -> Result<(), StoreError> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_store_reopens_while_a_spawning_child_still_holds_its_descriptor() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("orbist.redb");
        let store = Store::open(&path).unwrap();
        let Store { _lease: held, .. } = &store;
        let inherited = held.0.try_clone().unwrap();
        drop(store);
        Store::open(&path).unwrap();
        drop(inherited);
    }

    #[test]
    fn records_with_prefix_filters_scope_and_preserves_unicode_order() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("orbist.redb");
        let store = Store::open(&path).unwrap();
        let keys = [
            (Scope::Devices, "turn/a/0"),
            (Scope::Log, "turn/a/1"),
            (Scope::Engine, "task/1"),
            (Scope::Engine, "turn/a/z"),
            (Scope::Engine, "turn/a/\u{00e9}"),
            (Scope::Engine, "turn/a/0"),
            (Scope::Engine, "turn/a/\u{1f600}"),
            (Scope::Engine, "turn/b/0"),
        ];
        let changes: Vec<Change> = keys
            .into_iter()
            .map(|(scope, key)| {
                Change::Put(Record {
                    scope,
                    key: key.to_owned(),
                    updated_at: 0,
                    value: serde_json::json!(key),
                })
            })
            .collect();
        store.apply(&changes).unwrap();

        let matched = store.records_with_prefix(Scope::Engine, "turn/a/").unwrap();
        let matched_keys: Vec<&str> = matched.iter().map(|record| record.key.as_str()).collect();
        assert_eq!(
            matched_keys,
            vec![
                "turn/a/0",
                "turn/a/z",
                "turn/a/\u{00e9}",
                "turn/a/\u{1f600}"
            ]
        );
        assert_eq!(store.records(Scope::Engine).unwrap().len(), 6);
        assert_eq!(store.records(Scope::Devices).unwrap().len(), 1);
    }
}
