use orbist_store::{
    CURRENT_SCHEMA, Change, Confirmation, MIGRATIONS, Migration, Record, Scope, Store, StoreError,
};
use serde_json::json;
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

fn seed_v1(path: &Path) -> Result {
    Store::open_with(path, &[])?.apply(&[
        Change::Put(Record {
            scope: Scope::Engine,
            key: "settings".into(),
            updated_at: 2,
            value: json!({"revision":3,"tool_version":"old"}),
        }),
        Change::Put(Record {
            scope: Scope::Engine,
            key: "task".into(),
            updated_at: 5,
            value: json!({"worktree_ref":"tree-1","credential_ref":"ref-1","status":"running"}),
        }),
        Change::Put(Record {
            scope: Scope::Credentials,
            key: "ref-1".into(),
            updated_at: 1,
            value: json!({"keychain":"slot-1"}),
        }),
    ])?;
    Ok(())
}

fn seed(path: &Path) -> Result {
    Store::open(path)?.apply(&[
        Change::Put(Record {
            scope: Scope::Engine,
            key: "settings".into(),
            updated_at: 2,
            value: json!({"revision":3,"tool":"old"}),
        }),
        Change::Put(Record {
            scope: Scope::Engine,
            key: "task".into(),
            updated_at: 5,
            value: json!({"worktree":"tree-1","credential":"ref-1","status":"running"}),
        }),
        Change::Put(Record {
            scope: Scope::Credentials,
            key: "ref-1".into(),
            updated_at: 1,
            value: json!({"keychain":"slot-1"}),
        }),
    ])?;
    Ok(())
}

fn upgrade(mut rows: Vec<Record>) -> std::result::Result<Vec<Record>, String> {
    let setting = rows
        .iter_mut()
        .find(|row| row.key == "settings")
        .ok_or("missing settings")?;
    if setting.value["tool"] != "old" {
        return Err("already upgraded".into());
    }
    setting.value["tool"] = json!("new");
    Ok(rows)
}

#[test]
fn skip_legacy_stores() -> Result {
    let dir = tempdir()?;
    for legacy in ["Firstmate", "Infinitary"] {
        let folder = dir.path().join(legacy);
        fs::create_dir(&folder)?;
        seed(&folder.join("orbist.redb"))?;
    }
    let snapshot = || {
        ["Firstmate", "Infinitary"]
            .map(|name| fs::read(dir.path().join(name).join("orbist.redb")))
            .into_iter()
            .collect::<std::io::Result<Vec<_>>>()
    };
    let before = snapshot()?;
    #[cfg(target_os = "linux")]
    let legacy = ["Firstmate", "Infinitary"].map(|name| dir.path().join(name).join("orbist.redb"));
    #[cfg(target_os = "linux")]
    for path in &legacy {
        fs::File::open(path)?
            .set_times(fs::FileTimes::new().set_accessed(std::time::UNIX_EPOCH))?;
    }
    let fresh = Store::open(&dir.path().join("orbist.redb"))?;
    assert_eq!(
        fresh.export(&[Scope::Engine, Scope::Credentials])?.records,
        Vec::<Record>::new()
    );
    #[cfg(target_os = "linux")]
    for path in &legacy {
        assert_eq!(fs::metadata(path)?.accessed()?, std::time::UNIX_EPOCH);
    }
    assert_eq!(snapshot()?, before);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn migrate_v1_to_v2(rows: Vec<Record>) -> std::result::Result<Vec<Record>, String> {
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

const EXAMPLE_UPGRADE: &[Migration] = &[migrate_v1_to_v2];
const NEXT_UPGRADE: &[Migration] = &[upgrade];

#[test]
fn migrate_orbist_links() -> Result {
    let dir = tempdir()?;
    let path = dir.path().join("db");
    seed_v1(&path)?;
    let scopes = [Scope::Engine, Scope::Credentials];
    let mut expected = Store::open(&path)?.export(&scopes)?;
    expected.schema = CURRENT_SCHEMA + 1;
    expected.records[0].value = json!({"revision":3,"tool":"old"});
    expected.records[1].value =
        json!({"worktree":"tree-1","credential":"ref-1","status":"running"});
    for _ in 0..2 {
        assert_eq!(
            Store::open_with(&path, EXAMPLE_UPGRADE)?.export(&scopes)?,
            expected
        );
    }
    assert!(matches!(
        Store::open(&path),
        Err(StoreError::Newer {
            found: 2,
            supported: CURRENT_SCHEMA
        })
    ));
    Ok(())
}

fn child(test: &str, path: &Path, phase: &str) -> Result {
    let status = Command::new(std::env::current_exe()?)
        .args(["--exact", test])
        .env("ORBIST_CHILD_PATH", path)
        .env("ORBIST_PHASE", phase)
        .status()?;
    assert_eq!(status.code(), Some(73));
    Ok(())
}

#[test]
fn interrupt_migration() -> Result {
    const CRASH_DURING: &[Migration] = &[|_| std::process::exit(73)];
    if let Some(path) = std::env::var_os("ORBIST_CHILD_PATH") {
        let path = Path::new(&path);
        match std::env::var("ORBIST_PHASE")?.as_str() {
            "before" => std::process::exit(73),
            "during" => {
                Store::open_with(path, CRASH_DURING)?;
            }
            _ => {
                let _store = Store::open_with(path, NEXT_UPGRADE)?;
                std::process::exit(73)
            }
        }
        return Err("migration did not run".into());
    }
    let dir = tempdir()?;
    let path = dir.path().join("db");
    seed(&path)?;
    let before = fs::read(&path)?;
    for phase in ["before", "during"] {
        child("interrupt_migration", &path, phase)?;
        assert_eq!(fs::read(&path)?, before);
    }
    assert!(dir.path().join("db.migrating").exists());
    fs::write(dir.path().join("db.migrating"), &before[..before.len() / 2])?;
    child("interrupt_migration", &path, "after")?;
    let export =
        Store::open_with(&path, NEXT_UPGRADE)?.export(&[Scope::Engine, Scope::Credentials])?;
    assert_eq!(export.schema, CURRENT_SCHEMA + 1);
    assert_eq!(export.records.len(), 3);
    assert_eq!(export.records[0].value["tool"], "new");
    Ok(())
}

#[test]
fn protect_newer_store() -> Result {
    #[cfg(target_os = "linux")]
    if let Some(path) = std::env::var_os("ORBIST_LIMITED_STAGE") {
        let error = Store::open_with(Path::new(&path), NEXT_UPGRADE)
            .err()
            .ok_or("migration exceeded quota")?;
        assert!(matches!(&error,StoreError::Io(io) if io.kind()==std::io::ErrorKind::FileTooLarge));
        assert!(error.to_string().contains("disk space"));
        return Ok(());
    }
    let dir = tempdir()?;
    let path = dir.path().join("db");
    seed(&path)?;
    let before = fs::read(&path)?;
    #[cfg(target_os = "linux")]
    {
        let status = Command::new("bash")
            .args([
                "-c",
                r#"trap '' XFSZ && ulimit -f 1 && exec "$1" --exact protect_newer_store"#,
                "limit",
            ])
            .arg(std::env::current_exe()?)
            .env("ORBIST_LIMITED_STAGE", &path)
            .output()?;
        assert!(status.status.success(), "{status:?}");
        assert_eq!(fs::read(&path)?, before);
        fs::remove_file(dir.path().join("db.migrating"))?;
    }
    fs::create_dir(dir.path().join("db.migrating"))?;
    assert!(matches!(
        Store::open_with(&path, NEXT_UPGRADE),
        Err(StoreError::Io(_))
    ));
    assert_eq!(fs::read(&path)?, before);
    fs::remove_dir(dir.path().join("db.migrating"))?;
    drop(Store::open_with(&path, NEXT_UPGRADE)?);
    let newer = fs::read(&path)?;
    assert!(matches!(
        Store::open(&path),
        Err(StoreError::Newer {
            found: 2,
            supported: CURRENT_SCHEMA
        })
    ));
    assert_eq!(fs::read(&path)?, newer);
    fs::write(&path, b"broken")?;
    let error = Store::open(&path).err().ok_or("opened corrupt store")?;
    assert!(error.to_string().contains("backup"));
    assert_eq!(fs::read(&path)?, b"broken");
    Ok(())
}

#[test]
fn race_upgrade_open() -> Result {
    static PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    const RACE_MIGRATIONS: &[Migration] = &[|rows| {
        child(
            "race_upgrade_open",
            PATH.get().ok_or("missing path")?,
            "race",
        )
        .map_err(|e| e.to_string())?;
        upgrade(rows)
    }];
    if let Some(path) = std::env::var_os("ORBIST_CHILD_PATH") {
        for migrations in [MIGRATIONS, NEXT_UPGRADE] {
            assert!(matches!(
                Store::open_with(Path::new(&path), migrations),
                Err(StoreError::Locked)
            ));
        }
        std::process::exit(73)
    }
    let dir = tempdir()?;
    let path = dir.path().join("db");
    seed(&path)?;
    assert!(PATH.set(path.clone()).is_ok());
    Store::open_with(&path, RACE_MIGRATIONS)?;
    assert!(matches!(Store::open(&path), Err(StoreError::Newer { .. })));
    Ok(())
}

#[test]
fn scope_destructive_actions() -> Result {
    let dir = tempdir()?;
    let path = dir.path().join("db");
    seed(&path)?;
    let store = Store::open(&path)?;
    let engine = [Scope::Engine];
    let preview = store.export(&engine)?;
    assert_eq!(preview.records.len(), 2);
    assert!(preview.records.iter().all(|row| row.scope == Scope::Engine));
    let retention = Confirmation::Retain(Scope::Engine, 5);
    for confirmation in [
        Confirmation::Missing,
        Confirmation::Retain(Scope::Credentials, 5),
        Confirmation::Retain(Scope::Engine, 6),
        Confirmation::Reset(&engine),
    ] {
        assert!(matches!(
            store.retain(Scope::Engine, 5, confirmation),
            Err(StoreError::Unconfirmed)
        ));
    }
    for confirmation in [
        Confirmation::Missing,
        Confirmation::Reset(&[Scope::Credentials]),
        retention,
    ] {
        assert!(matches!(
            store.reset(&engine, confirmation),
            Err(StoreError::Unconfirmed)
        ));
    }
    assert_eq!(store.export(&engine)?, preview);
    assert_eq!(store.retain(Scope::Engine, 5, retention)?, 1);
    assert_eq!(store.records(Scope::Engine)?[0].key, "task");
    store.reset(&engine, Confirmation::Reset(&engine))?;
    assert_eq!(store.records(Scope::Engine)?, Vec::<Record>::new());
    assert_eq!(store.records(Scope::Credentials)?.len(), 1);
    Ok(())
}
