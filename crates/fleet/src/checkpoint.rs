pub mod checkout;
pub mod handoff;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Component, Path, PathBuf},
    process::Command,
    time::{Duration, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use orbist_domain::tasks::AttemptId;
use orbist_store::{Change, Scope};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    Durable, ReplicaError,
    durable::{find, put},
};

pub const RECOVERY_TARGET: Duration = Duration::from_secs(10);

const CACHES: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "__pycache__",
    ".cache",
    ".venv",
];

#[derive(Debug, thiserror::Error)]
pub enum CheckpointError {
    #[error(transparent)]
    Busy(#[from] checkout::CheckoutBusy),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Durability(#[from] ReplicaError),
    #[error("git failed: {0}")]
    Git(String),
    #[error("checkpoint is incomplete or unsafe: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnEvidence {
    pub attempt: AttemptId,
    pub objective: String,
    pub acceptance: Vec<String>,
    pub completed: Vec<String>,
    pub tool_results: Vec<String>,
    pub provider_session: Option<String>,
    pub artifacts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub evidence: TurnEvidence,
    pub base: Option<String>,
    pub files: BTreeMap<String, String>,
    pub deleted: Vec<String>,
    pub staged: BTreeMap<String, String>,
    pub staged_deletions: Vec<String>,
    pub captured_at: u64,
}

impl Checkpoint {
    pub fn latest(
        source: &impl Durable,
        attempt: &AttemptId,
    ) -> Result<Option<Self>, ReplicaError> {
        find(source, Scope::Checkpoints, &attempt.0)
    }

    fn contents(&self) -> BTreeSet<String> {
        self.files
            .values()
            .chain(self.staged.values())
            .cloned()
            .chain(self.base.as_deref().map(bundle_key))
            .collect()
    }
}

pub const CHECKPOINT_FORMAT: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    pub format: u32,
    pub checkpoint: Checkpoint,
    pub blobs: BTreeMap<String, String>,
}

impl Package {
    pub fn latest(
        source: &impl Durable,
        attempt: &AttemptId,
    ) -> Result<Option<Self>, CheckpointError> {
        let Some(checkpoint) = Checkpoint::latest(source, attempt)? else {
            return Ok(None);
        };
        let wanted = checkpoint.contents();
        let blobs = source
            .records(Scope::Blobs)?
            .into_iter()
            .filter(|record| wanted.contains(&record.key))
            .filter_map(|record| Some((record.key, record.value.as_str()?.to_owned())))
            .collect();
        Ok(Some(Self {
            format: CHECKPOINT_FORMAT,
            checkpoint,
            blobs,
        }))
    }
}

pub fn receive(target: &mut impl Durable, package: &Package) -> Result<(), CheckpointError> {
    if package.format != CHECKPOINT_FORMAT {
        return Err(CheckpointError::Invalid(format!(
            "unsupported checkpoint format {}",
            package.format
        )));
    }
    let checkpoint = &package.checkpoint;
    let attempt = &checkpoint.evidence.attempt;
    if Checkpoint::latest(target, attempt)?
        .is_some_and(|held| held.captured_at >= checkpoint.captured_at)
    {
        return Ok(());
    }
    let held: BTreeSet<String> = target
        .records(Scope::Blobs)?
        .into_iter()
        .map(|record| record.key)
        .collect();
    let mut changes = Vec::new();
    for key in checkpoint.contents() {
        match package.blobs.get(&key) {
            Some(encoded) => {
                let intact = key.starts_with(BUNDLE)
                    || STANDARD
                        .decode(encoded)
                        .is_ok_and(|content| hex(&Sha256::digest(&content)) == key);
                if !intact {
                    return Err(CheckpointError::Invalid(format!("corrupt content {key}")));
                }
                changes.push(put(Scope::Blobs, &key, encoded, 0)?);
            }
            None if held.contains(&key) => {}
            None => return Err(CheckpointError::Invalid(format!("missing content {key}"))),
        }
    }
    let now = checkpoint.captured_at;
    changes.push(put(Scope::Checkpoints, &attempt.0, checkpoint, now)?);
    let kept = format!("{}@{now:020}", attempt.0);
    changes.push(put(Scope::Checkpoints, &kept, checkpoint, now)?);
    Ok(target.record(&changes)?)
}

pub fn received(
    target: &impl Durable,
    attempt: &AttemptId,
) -> Result<Vec<Checkpoint>, ReplicaError> {
    let prefix = format!("{}@", attempt.0);
    let mut kept: Vec<Checkpoint> = target
        .records(Scope::Checkpoints)?
        .into_iter()
        .filter(|record| record.key.starts_with(&prefix))
        .map(|record| serde_json::from_value(record.value))
        .collect::<Result<_, _>>()?;
    kept.sort_by_key(|checkpoint| checkpoint.captured_at);
    Ok(kept)
}

#[derive(Debug, PartialEq, Eq)]
pub struct Captured {
    pub transferred: Vec<String>,
}

struct Upload {
    present: BTreeSet<String>,
    changes: Vec<Change>,
    transferred: Vec<String>,
}

impl Upload {
    fn add(&mut self, key: &str, content: &[u8]) -> Result<bool, ReplicaError> {
        let new = self.present.insert(key.to_owned());
        if new {
            let encoded = STANDARD.encode(content);
            self.changes.push(put(Scope::Blobs, key, &encoded, 0)?);
        }
        Ok(new)
    }
}

struct Listing {
    base: Option<String>,
    paths: Vec<String>,
    deleted: Vec<String>,
}

fn listing(root: &Path) -> Result<Listing, CheckpointError> {
    let head = root
        .join(".git")
        .exists()
        .then(|| git_text(root, &["rev-parse", "--verify", "HEAD"]).ok())
        .flatten();
    Ok(if let Some(base) = head {
        let (paths, deleted) = changed(root)?;
        Listing {
            base: Some(base),
            paths,
            deleted,
        }
    } else {
        let mut paths = Vec::new();
        walk(root, root, &mut paths)?;
        Listing {
            base: None,
            paths,
            deleted: Vec::new(),
        }
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsent {
    pub path: String,
    pub changed_at: u64,
}

fn modified(root: &Path, name: &str) -> u64 {
    root.join(name)
        .ancestors()
        .find_map(|path| path.metadata().ok()?.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .unwrap_or_default()
}

pub fn unsent(root: &Path, last: Option<&Checkpoint>) -> Result<Vec<Unsent>, CheckpointError> {
    let Listing {
        base,
        paths,
        deleted,
    } = listing(root)?;
    let mut names: BTreeSet<&String> = paths.iter().collect();
    if let Some(last) = last {
        names.extend(last.files.keys());
        names.extend(deleted.iter().filter(|name| !last.deleted.contains(name)));
    }
    let mut changed = Vec::new();
    for name in names {
        let now = match fs::read(root.join(name)) {
            Ok(content) => Some(hex(&Sha256::digest(&content))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let kept = last.and_then(|last| last.files.get(name));
        let removed = now.is_none() && deleted.contains(name);
        if now.as_ref() != kept
            || (removed && last.is_some_and(|last| !last.deleted.contains(name)))
        {
            changed.push(Unsent {
                path: name.clone(),
                changed_at: modified(root, name),
            });
        }
    }
    if let Some(last) = last
        && last.base != base
    {
        changed.push(Unsent {
            path: "HEAD".to_owned(),
            changed_at: modified(root, ".git/HEAD"),
        });
    }
    Ok(changed)
}

pub fn capture(
    root: &Path,
    evidence: TurnEvidence,
    target: &mut impl Durable,
    now: u64,
) -> Result<Captured, CheckpointError> {
    let mut upload = Upload {
        present: target
            .records(Scope::Blobs)?
            .into_iter()
            .map(|record| record.key)
            .collect(),
        changes: Vec::new(),
        transferred: Vec::new(),
    };
    let Listing {
        base,
        paths,
        deleted,
    } = listing(root)?;
    if let Some(base) = &base {
        let key = bundle_key(base);
        if !upload.present.contains(&key) {
            upload.add(&key, &git(root, &["bundle", "create", "-", "HEAD"])?)?;
        }
    }
    let mut files = BTreeMap::new();
    for path in paths {
        let content = fs::read(root.join(&path))?;
        let hash = hex(&Sha256::digest(&content));
        if upload.add(&hash, &content)? {
            upload.transferred.push(path.clone());
        }
        files.insert(path, hash);
    }
    let mut staged = BTreeMap::new();
    let mut staged_deletions = Vec::new();
    if base.is_some() {
        staged_deletions = indexed(root, "D")?;
        for path in indexed(root, "ACMT")? {
            let content = git(root, &["cat-file", "blob", &format!(":{path}")])?;
            let hash = hex(&Sha256::digest(&content));
            if upload.add(&hash, &content)? && files.get(&path) != Some(&hash) {
                upload.transferred.push(path.clone());
            }
            staged.insert(path, hash);
        }
    }
    let checkpoint = Checkpoint {
        evidence,
        base,
        files,
        deleted,
        staged,
        staged_deletions,
        captured_at: now,
    };
    upload.changes.push(put(
        Scope::Checkpoints,
        &checkpoint.evidence.attempt.0,
        &checkpoint,
        now,
    )?);
    target.record(&upload.changes)?;
    upload.transferred.sort();
    Ok(Captured {
        transferred: upload.transferred,
    })
}

pub fn restore(
    source: &impl Durable,
    checkpoint: &Checkpoint,
    destination: &Path,
) -> Result<(), CheckpointError> {
    orbist_trace::skip!("Delegates to restore_except, which records the restore");
    restore_except(source, checkpoint, destination, None)
}

pub fn restore_except(
    source: &impl Durable,
    checkpoint: &Checkpoint,
    destination: &Path,
    except_run: Option<&str>,
) -> Result<(), CheckpointError> {
    orbist_trace::event!("checkpoint.restore_started", "except_run": except_run);
    let _reservation = checkout::Reservation::restore(destination, except_run)?;
    restore_reserved(source, checkpoint, destination)
}

pub(crate) fn restore_reserved(
    source: &impl Durable,
    checkpoint: &Checkpoint,
    destination: &Path,
) -> Result<(), CheckpointError> {
    orbist_trace::event!("checkpoint.restore_applied");
    let blobs: BTreeMap<String, serde_json::Value> = source
        .records(Scope::Blobs)?
        .into_iter()
        .map(|record| (record.key, record.value))
        .collect();
    let blob = |key: &str| {
        blobs
            .get(key)
            .and_then(serde_json::Value::as_str)
            .and_then(|encoded| STANDARD.decode(encoded).ok())
            .ok_or_else(|| CheckpointError::Invalid(format!("missing content {key}")))
    };
    if let Some(base) = &checkpoint.base {
        let bundle = destination.join(".orbist.bundle");
        fs::create_dir_all(destination)?;
        fs::write(&bundle, blob(&bundle_key(base))?)?;
        git(destination, &["init", "-q"])?;
        git(destination, &["fetch", "-q", ".orbist.bundle", "HEAD"])?;
        git(destination, &["checkout", "-q", base])?;
        fs::remove_file(bundle)?;
    }
    for (name, hash) in &checkpoint.staged {
        write_inside(destination, name, &blob(hash)?)?;
        git(destination, &["add", "-f", "--", name])?;
    }
    for name in &checkpoint.staged_deletions {
        inside(destination, name)?;
        git(destination, &["rm", "-q", "--cached", "--", name])?;
    }
    for path in &checkpoint.deleted {
        let path = inside(destination, path)?;
        if path.symlink_metadata().is_ok() {
            fs::remove_file(path)?;
        }
    }
    for (name, hash) in &checkpoint.files {
        write_inside(destination, name, &blob(hash)?)?;
    }
    Ok(())
}

fn write_inside(root: &Path, name: &str, content: &[u8]) -> Result<(), CheckpointError> {
    let path = inside(root, name)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    Ok(fs::write(path, content)?)
}

fn indexed(root: &Path, filter: &str) -> Result<Vec<String>, CheckpointError> {
    let filter = format!("--diff-filter={filter}");
    git(
        root,
        &[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
            &filter,
        ],
    )?
    .split(|byte| *byte == 0)
    .filter(|name| !name.is_empty())
    .map(|name| {
        str::from_utf8(name)
            .map(str::to_owned)
            .map_err(|_| unreadable_name(Path::new(&*String::from_utf8_lossy(name))))
    })
    .collect()
}

fn inside(root: &Path, name: &str) -> Result<PathBuf, CheckpointError> {
    let relative = Path::new(name);
    let safe = relative
        .components()
        .all(|part| matches!(part, Component::Normal(part) if part != ".git"));
    if safe {
        Ok(root.join(relative))
    } else {
        Err(CheckpointError::Invalid(format!("path {name}")))
    }
}

fn unreadable_name(path: &Path) -> CheckpointError {
    CheckpointError::Invalid(format!("path name is not UTF-8: {}", path.display()))
}

fn walk(root: &Path, directory: &Path, paths: &mut Vec<String>) -> Result<(), CheckpointError> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let cache = entry
                .file_name()
                .to_str()
                .is_some_and(|name| CACHES.contains(&name));
            if !cache {
                walk(root, &entry.path(), paths)?;
            }
        } else if kind.is_file() {
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .ok_or_else(|| unreadable_name(&path))?;
            paths.push(name.to_owned());
        }
    }
    Ok(())
}

fn changed(root: &Path) -> Result<(Vec<String>, Vec<String>), CheckpointError> {
    let status = git(
        root,
        &["status", "--porcelain", "-z", "--no-renames", "-uall"],
    )?;
    let mut paths = Vec::new();
    let mut deleted = Vec::new();
    for entry in status.split(|byte| *byte == 0) {
        let Some(name) = entry.get(3..) else {
            continue;
        };
        let name = str::from_utf8(name)
            .map_err(|_| unreadable_name(Path::new(&*String::from_utf8_lossy(name))))?;
        if entry.starts_with(b"?? ") && name.split('/').any(|part| CACHES.contains(&part)) {
            continue;
        }
        match fs::symlink_metadata(root.join(name)) {
            Ok(metadata) if metadata.is_file() => paths.push(name.to_owned()),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => deleted.push(name.to_owned()),
            Err(error) => return Err(error.into()),
        }
    }
    Ok((paths, deleted))
}

fn git(root: &Path, arguments: &[&str]) -> Result<Vec<u8>, CheckpointError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(arguments)
        .output()?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(CheckpointError::Git(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ))
    }
}

fn git_text(root: &Path, arguments: &[&str]) -> Result<String, CheckpointError> {
    Ok(String::from_utf8_lossy(&git(root, arguments)?)
        .trim()
        .to_owned())
}

const BUNDLE: &str = "bundle-";

fn bundle_key(base: &str) -> String {
    format!("{BUNDLE}{base}")
}

#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 0x0f])
        .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
        .collect()
}
