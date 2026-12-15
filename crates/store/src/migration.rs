use std::{
    fs::{self, File},
    path::Path,
};

use redb::{Database, ReadOnlyDatabase, ReadableDatabase, ReadableTable, TableDefinition};

use crate::{Change, Migration, Record, Scope, StoreError, records};

const META: TableDefinition<&str, u64> = TableDefinition::new("meta");
const SCHEMA_KEY: &str = "schema";

pub(crate) fn supported(migrations: &[Migration]) -> u64 {
    migrations.iter().fold(1, |version, _| version + 1)
}

pub(crate) fn upgrade(
    mut records: Vec<Record>,
    from: u64,
    migrations: &[Migration],
) -> Result<Vec<Record>, StoreError> {
    let supported = supported(migrations);
    if from > supported {
        return Err(StoreError::Newer {
            found: from,
            supported,
        });
    }
    let applied = usize::try_from(from.saturating_sub(1)).unwrap_or(usize::MAX);
    for (version, migration) in (from..).zip(migrations.iter().skip(applied)) {
        records = migration(records).map_err(|reason| StoreError::Migration {
            from: version,
            to: version + 1,
            reason,
        })?;
    }
    Ok(records)
}

pub(crate) fn prepare(
    path: &Path,
    staging: &Path,
    migrations: &[Migration],
) -> Result<(), StoreError> {
    if !path.try_exists()? {
        create(staging, supported(migrations))?;
        return publish(staging, path);
    }
    let found = version(path, staging)?;
    let supported = supported(migrations);
    if found > supported {
        return Err(StoreError::Newer { found, supported });
    }
    if found < supported {
        fs::copy(path, staging)?;
        if let Err(error) = migrate(staging, found, migrations) {
            fs::remove_file(staging)?;
            return Err(error);
        }
        publish(staging, path)?;
    }
    Ok(())
}

fn create(path: &Path, version: u64) -> Result<(), StoreError> {
    let database = Database::create(path).map_err(StoreError::database)?;
    let transaction = database.begin_write().map_err(StoreError::database)?;
    records::apply(&transaction, &[])?;
    transaction
        .open_table(META)
        .map_err(StoreError::database)?
        .insert(SCHEMA_KEY, version)
        .map_err(StoreError::database)?;
    transaction.commit().map_err(StoreError::database)
}

fn version(path: &Path, scratch: &Path) -> Result<u64, StoreError> {
    if let Ok(database) = ReadOnlyDatabase::open(path) {
        return read_version(&database);
    }
    fs::copy(path, scratch)?;
    let version = Database::open(scratch)
        .map_err(StoreError::database)
        .and_then(|database| read_version(&database));
    fs::remove_file(scratch)?;
    version
}

fn read_version(database: &impl ReadableDatabase) -> Result<u64, StoreError> {
    database
        .begin_read()
        .map_err(StoreError::database)?
        .open_table(META)
        .map_err(StoreError::database)?
        .get(SCHEMA_KEY)
        .map_err(StoreError::database)?
        .map(|version| version.value())
        .ok_or_else(|| StoreError::Damaged("schema version is missing".to_owned()))
}

fn migrate(path: &Path, from: u64, migrations: &[Migration]) -> Result<(), StoreError> {
    let database = Database::open(path).map_err(StoreError::database)?;
    let read = database.begin_read().map_err(StoreError::database)?;
    let mut before = Vec::new();
    for scope in Scope::ALL {
        before.extend(records::read(&read, scope)?);
    }
    drop(read);
    let mut changes: Vec<Change> = before
        .iter()
        .map(|record| Change::Delete {
            scope: record.scope,
            key: record.key.clone(),
        })
        .collect();
    changes.extend(
        upgrade(before, from, migrations)?
            .into_iter()
            .map(Change::Put),
    );
    let transaction = database.begin_write().map_err(StoreError::database)?;
    records::apply(&transaction, &changes)?;
    transaction
        .open_table(META)
        .map_err(StoreError::database)?
        .insert(SCHEMA_KEY, supported(migrations))
        .map_err(StoreError::database)?;
    transaction.commit().map_err(StoreError::database)
}

pub(crate) fn publish(staging: &Path, path: &Path) -> Result<(), StoreError> {
    File::options().write(true).open(staging)?.sync_all()?;
    fs::rename(staging, path)?;
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty());
        File::open(parent.unwrap_or(Path::new(".")))?.sync_all()?;
    }
    Ok(())
}
