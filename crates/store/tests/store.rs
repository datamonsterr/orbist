#![allow(clippy::unwrap_used, clippy::panic)]

use std::{
    fs,
    path::{Path, PathBuf},
};

use orbist_store::{
    CURRENT_SCHEMA, Change, Confirmation, MIGRATIONS, Migration, Record, Scope, Store, StoreError,
};
use serde_json::json;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orbist-store-{name}-{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    dir.join("orbist.redb")
}

fn record(scope: Scope, key: &str, updated_at: u64) -> Record {
    Record {
        scope,
        key: key.into(),
        updated_at,
        value: json!({ "name": key }),
    }
}

fn seeded(path: &Path) -> Store {
    let store = Store::open(path).unwrap();
    store
        .apply(&[
            Change::Put(record(Scope::Devices, "box", 1)),
            Change::Put(record(Scope::Attempts, "old", 1)),
            Change::Put(record(Scope::Attempts, "new", 9)),
        ])
        .unwrap();
    store
}

fn keys(store: &Store, scope: Scope) -> Vec<String> {
    store
        .records(scope)
        .unwrap()
        .into_iter()
        .map(|record| record.key)
        .collect()
}

#[allow(clippy::unnecessary_wraps)]
fn rename(records: Vec<Record>) -> Result<Vec<Record>, String> {
    Ok(records
        .into_iter()
        .map(|record| Record {
            value: json!({ "renamed": record.key }),
            ..record
        })
        .collect())
}

fn interrupted(_: Vec<Record>) -> Result<Vec<Record>, String> {
    Err("power lost".into())
}

#[test]
fn records_survive_reopening() {
    let path = scratch("reopen");
    drop(seeded(&path));
    let store = Store::open(&path).unwrap();
    assert_eq!(keys(&store, Scope::Devices), ["box"]);
}

#[test]
fn a_second_writer_is_refused_until_the_first_releases() {
    let path = scratch("lease");
    let first = seeded(&path);
    assert!(matches!(Store::open(&path), Err(StoreError::Locked)));
    drop(first);
    Store::open(&path).unwrap();
}

#[test]
fn deletes_are_applied_with_puts() {
    let path = scratch("delete");
    let store = seeded(&path);
    store
        .apply(&[Change::Delete {
            scope: Scope::Devices,
            key: "box".into(),
        }])
        .unwrap();
    assert_eq!(keys(&store, Scope::Devices), [""; 0]);
}

#[test]
fn a_completed_migration_replaces_the_original() {
    const NEXT: &[Migration] = &[MIGRATIONS[0], rename];
    let path = scratch("migrate");
    drop(seeded(&path));
    let store = Store::open_with(&path, NEXT).unwrap();
    assert_eq!(
        store.records(Scope::Devices).unwrap()[0].value,
        json!({ "renamed": "box" })
    );
}

#[test]
fn an_interrupted_migration_preserves_the_original_and_can_be_retried() {
    const INTERRUPTED: &[Migration] = &[MIGRATIONS[0], interrupted];
    const NEXT: &[Migration] = &[MIGRATIONS[0], rename];
    let path = scratch("interrupted");
    drop(seeded(&path));
    let before = fs::read(&path).unwrap();
    assert!(matches!(
        Store::open_with(&path, INTERRUPTED),
        Err(StoreError::Migration { from: 2, to: 3, .. })
    ));
    assert_eq!(fs::read(&path).unwrap(), before);

    fs::write(path.with_extension("redb.migrating"), b"half written").unwrap();
    let store = Store::open_with(&path, NEXT).unwrap();
    assert_eq!(keys(&store, Scope::Devices), ["box"]);
}

#[test]
fn a_newer_store_is_refused_and_left_untouched() {
    const NEXT: &[Migration] = &[MIGRATIONS[0], rename];
    let path = scratch("newer");
    drop(seeded(&path));
    drop(Store::open_with(&path, NEXT).unwrap());
    let before = fs::read(&path).unwrap();
    assert!(matches!(
        Store::open(&path),
        Err(StoreError::Newer {
            found: 3,
            supported: CURRENT_SCHEMA
        })
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn export_round_trips_the_chosen_scopes() {
    let source = seeded(&scratch("export-source"));
    let export = source.export(&[Scope::Attempts]).unwrap();
    let text = serde_json::to_string(&export).unwrap();

    let target = Store::open(&scratch("export-target")).unwrap();
    target.import(serde_json::from_str(&text).unwrap()).unwrap();
    assert_eq!(keys(&target, Scope::Attempts), ["new", "old"]);
    assert_eq!(keys(&target, Scope::Devices), [""; 0]);
}

#[test]
fn retention_removes_only_older_records_in_its_scope() {
    let store = seeded(&scratch("retain"));
    assert_eq!(
        store
            .retain(Scope::Attempts, 5, Confirmation::Retain(Scope::Attempts, 5))
            .unwrap(),
        1
    );
    assert_eq!(keys(&store, Scope::Attempts), ["new"]);
    assert_eq!(keys(&store, Scope::Devices), ["box"]);
}

#[test]
fn reset_needs_confirmation_and_clears_only_the_named_scopes() {
    let store = seeded(&scratch("reset"));
    assert!(matches!(
        store.reset(&[Scope::Attempts], Confirmation::Missing),
        Err(StoreError::Unconfirmed)
    ));
    assert_eq!(keys(&store, Scope::Attempts).len(), 2);
    store
        .reset(&[Scope::Attempts], Confirmation::Reset(&[Scope::Attempts]))
        .unwrap();
    assert_eq!(keys(&store, Scope::Attempts), [""; 0]);
    assert_eq!(keys(&store, Scope::Devices), ["box"]);
}
