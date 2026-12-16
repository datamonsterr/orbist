use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use orbist_remote::handoff::{
    HANDOFF_STAGING_TTL, HandoffError, HandoffManifest, HandoffRefusal, MAX_HANDOFF_PACK_BYTES,
    Phase, Receipt, SensitivePathPolicy, VerifiedPack, generate_handoff_id, sha256_hex,
};
use serde::{Deserialize, Serialize};

use crate::checkpoint::{
    CheckpointError,
    checkout::{CheckoutBusy, Reservation},
};

use super::hardening::{GitOptions, GitRunner, Hardened, harden, refuse_includes_inside};
use super::validate::{DiffEntry, check_range, check_symlinks, parse_diff};
use super::{commit_exists, git_answer, invalid, single_line};

const MAX_ADMITTED_PACK_BYTES: usize = 2 * MAX_HANDOFF_PACK_BYTES;
const QUARANTINE_PREFIX: &str = "incoming-handoff-";
const HASH_BATCH: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RestoreTarget {
    FreshWorktree {
        repository: PathBuf,
        path: PathBuf,
        branch: String,
    },
    InPlace {
        worktree: PathBuf,
        branch: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreReceipt {
    pub worktree: PathBuf,
    pub branch: String,
    pub tip: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<String>,
    pub snapshot: String,
}

pub struct ImportRequest<'a> {
    pub key: &'a str,
    pub receipt_dir: &'a Path,
    pub target: RestoreTarget,
    pub policy: &'a SensitivePathPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOutcome {
    pub receipt: RestoreReceipt,
    pub deduplicated: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredImport {
    receipt: Vec<u8>,
    restored: Option<RestoreReceipt>,
}

struct Quarantine {
    dir: String,
    objects: String,
}

impl Quarantine {
    fn create(run: &GitRunner, cwd: &Path) -> Result<Self, HandoffError> {
        orbist_trace::event!("handoff.quarantine_created");
        let common = single_line(
            run,
            cwd,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let objects = format!("{common}/objects");
        let separator = if cfg!(windows) { ';' } else { ':' };
        if objects.contains([separator, '"', '\n']) {
            return Err(invalid(
                "The repository's object folder cannot hold a quarantine.",
            ));
        }
        sweep_quarantines(Path::new(&objects));
        let dir = format!("{objects}/{QUARANTINE_PREFIX}{}", generate_handoff_id()?);
        fs::create_dir(&dir).map_err(|e| {
            HandoffError::new(
                HandoffRefusal::Failed,
                format!("Cannot create a quarantine object folder: {e}"),
            )
        })?;
        Ok(Self { dir, objects })
    }

    fn env(&self) -> Vec<(String, String)> {
        orbist_trace::skip!("Pure quarantine environment pairs; paths are not traced");
        vec![
            ("GIT_OBJECT_DIRECTORY".to_owned(), self.dir.clone()),
            (
                "GIT_ALTERNATE_OBJECT_DIRECTORIES".to_owned(),
                self.objects.clone(),
            ),
            ("GIT_QUARANTINE_PATH".to_owned(), self.dir.clone()),
        ]
    }
}

impl Drop for Quarantine {
    fn drop(&mut self) {
        orbist_trace::skip!("Drop-time removal of the quarantine folder");
        drop(fs::remove_dir_all(&self.dir));
    }
}

fn sweep_quarantines(objects: &Path) {
    orbist_trace::event!("handoff.quarantine_swept");
    let Ok(entries) = fs::read_dir(objects) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let stale = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(QUARANTINE_PREFIX))
            && entry.metadata().and_then(|m| m.modified()).is_ok_and(|at| {
                now.duration_since(at)
                    .is_ok_and(|age| age > HANDOFF_STAGING_TTL)
            });
        if stale {
            drop(fs::remove_dir_all(entry.path()));
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    #[error(transparent)]
    Busy(#[from] CheckoutBusy),
    #[error(transparent)]
    Refused(#[from] HandoffError),
}

impl From<RestoreError> for HandoffError {
    fn from(error: RestoreError) -> Self {
        orbist_trace::skip!("Pure error conversion");
        match error {
            RestoreError::Busy(busy) => Self {
                busy: busy.runs.clone(),
                ..Self::new(HandoffRefusal::WorkspaceBusy, busy.to_string())
            },
            RestoreError::Refused(error) => error,
        }
    }
}

pub fn restore_pack(
    pack: &VerifiedPack,
    target: &RestoreTarget,
    policy: &SensitivePathPolicy,
) -> Result<RestoreReceipt, HandoffError> {
    orbist_trace::skip!("Delegates to restore_pack_except, which records the restore");
    Ok(restore_pack_except(pack, target, policy, None)?)
}

pub fn restore_pack_except(
    pack: &VerifiedPack,
    target: &RestoreTarget,
    policy: &SensitivePathPolicy,
    except_run: Option<&str>,
) -> Result<RestoreReceipt, RestoreError> {
    orbist_trace::event!("handoff.restore_started", "except_run": except_run);
    let manifest = pack.manifest();
    manifest.validate()?;
    pack.verify()?;
    let checkout = match target {
        RestoreTarget::FreshWorktree { path, .. } => path.as_path(),
        RestoreTarget::InPlace { worktree, .. } => worktree.as_path(),
    };
    let _reservation = match target {
        RestoreTarget::FreshWorktree { .. } => Reservation::tree(checkout, except_run),
        RestoreTarget::InPlace { .. } => Reservation::restore(checkout, except_run),
    }
    .map_err(|error| match error {
        CheckpointError::Busy(busy) => RestoreError::Busy(busy),
        other => {
            RestoreError::Refused(HandoffError::new(HandoffRefusal::Failed, other.to_string()))
        }
    })?;
    restore_reserved(pack, target, policy).map_err(RestoreError::Refused)
}

fn restore_reserved(
    pack: &VerifiedPack,
    target: &RestoreTarget,
    policy: &SensitivePathPolicy,
) -> Result<RestoreReceipt, HandoffError> {
    orbist_trace::event!("handoff.restore_reserved");
    let manifest = pack.manifest();
    let (cwd, branch, checkout) = match target {
        RestoreTarget::FreshWorktree {
            repository,
            path,
            branch,
        } => (repository.as_path(), branch.as_str(), path.as_path()),
        RestoreTarget::InPlace { worktree, branch } => {
            (worktree.as_path(), branch.as_str(), worktree.as_path())
        }
    };
    let hardened = harden(cwd, &[])?;
    let run = &hardened.run;
    ensure_git_destination(run, cwd, target)?;
    let object_format = single_line(run, cwd, &["rev-parse", "--show-object-format"])?;
    if object_format != manifest.object_format {
        return Err(invalid(format!(
            "The destination repository uses {object_format} object ids; the pack uses {}.",
            manifest.object_format
        )));
    }
    for prerequisite in &manifest.prerequisites {
        if !commit_exists(run, cwd, prerequisite)? {
            return Err(HandoffError::new(
                HandoffRefusal::NoCommonAncestor,
                format!("The destination repository lacks prerequisite commit {prerequisite}."),
            ));
        }
    }
    check_new_branch(run, cwd, branch)?;
    refuse_includes_inside(run, cwd, checkout)?;
    match target {
        RestoreTarget::FreshWorktree { path, .. } => {
            if !path.is_absolute() || path.to_str().is_none() {
                return Err(invalid("The new worktree path must be absolute UTF-8."));
            }
            if fs::symlink_metadata(path).is_ok() {
                return Err(invalid(format!("{} already exists.", path.display())));
            }
        }
        RestoreTarget::InPlace { worktree, .. } => {
            ensure_clean_checkout(run, worktree)?;
        }
    }
    {
        let quarantine = Quarantine::create(run, cwd)?;
        let checked = harden(cwd, &quarantine.env())?;
        unpack(&checked, cwd, pack, policy)?;
        admit(&checked, &hardened, cwd, manifest)?;
    }
    let worktree = match target {
        RestoreTarget::FreshWorktree {
            repository, path, ..
        } => restore_fresh(run, repository, path, branch, manifest)?,
        RestoreTarget::InPlace { worktree, .. } => {
            restore_in_place(run, worktree, branch, manifest)?
        }
    };
    Ok(RestoreReceipt {
        worktree,
        branch: branch.to_owned(),
        tip: manifest.tip.clone(),
        staged: manifest.staged.clone(),
        snapshot: manifest.snapshot.clone(),
    })
}

pub fn import_pack(
    pack: &VerifiedPack,
    request: &ImportRequest<'_>,
) -> Result<ImportOutcome, HandoffError> {
    orbist_trace::event!("handoff.import_started");
    let manifest = pack.manifest();
    manifest.validate()?;
    pack.verify()?;
    let frame = serde_json::json!({ "target": &request.target });
    let receipt_path = request
        .receipt_dir
        .join(format!("{}.json", sha256_hex(request.key.as_bytes())));
    let existing = load_stored_import(&receipt_path)?;
    let saved_bytes = existing.as_ref().map(|stored| stored.receipt.as_slice());
    let mut receipt = Receipt::load_or_reserve(request.key, &frame, manifest, saved_bytes)?;
    match receipt.phase() {
        Phase::Bound => {
            let restored = existing
                .and_then(|s| s.restored)
                .ok_or_else(|| invalid("Bound handoff receipt is missing restore metadata."))?;
            return Ok(ImportOutcome {
                receipt: restored,
                deduplicated: true,
            });
        }
        Phase::Prepared => {
            let restored = existing
                .and_then(|s| s.restored)
                .ok_or_else(|| invalid("Prepared handoff receipt is missing restore metadata."))?;
            let marker = restore_marker(&restored, &manifest.pack_sha256)?;
            receipt.bind(&marker)?;
            save_stored_import(
                &receipt_path,
                &StoredImport {
                    receipt: receipt.encode()?,
                    restored: Some(restored.clone()),
                },
            )?;
            return Ok(ImportOutcome {
                receipt: restored,
                deduplicated: true,
            });
        }
        Phase::Planned => {
            save_stored_import(
                &receipt_path,
                &StoredImport {
                    receipt: receipt.encode()?,
                    restored: None,
                },
            )?;
        }
    }
    let restored = restore_pack(pack, &request.target, request.policy)?;
    let marker = restore_marker(&restored, &manifest.pack_sha256)?;
    receipt.prepare(pack, &marker)?;
    save_stored_import(
        &receipt_path,
        &StoredImport {
            receipt: receipt.encode()?,
            restored: Some(restored.clone()),
        },
    )?;
    receipt.bind(&marker)?;
    save_stored_import(
        &receipt_path,
        &StoredImport {
            receipt: receipt.encode()?,
            restored: Some(restored.clone()),
        },
    )?;
    Ok(ImportOutcome {
        receipt: restored,
        deduplicated: false,
    })
}

fn restore_marker(restored: &RestoreReceipt, pack_sha256: &str) -> Result<String, HandoffError> {
    orbist_trace::skip!("Pure restore marker hash");
    let bytes = serde_json::to_vec(&(restored, pack_sha256))
        .map_err(|_| invalid("Cannot encode restore marker."))?;
    Ok(sha256_hex(&bytes))
}

fn load_stored_import(path: &Path) -> Result<Option<StoredImport>, HandoffError> {
    orbist_trace::skip!("Reads a stored import receipt; the contents are not traced");
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| invalid("Malformed stored handoff import receipt.")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(HandoffError::new(
            HandoffRefusal::Failed,
            format!("Cannot read handoff receipt: {err}"),
        )),
    }
}

fn save_stored_import(path: &Path, stored: &StoredImport) -> Result<(), HandoffError> {
    orbist_trace::event!("handoff.import_receipt_saved");
    let parent = path
        .parent()
        .ok_or_else(|| invalid("Receipt path has no parent directory."))?;
    fs::create_dir_all(parent).map_err(|e| {
        HandoffError::new(
            HandoffRefusal::Failed,
            format!("Cannot create receipt directory: {e}"),
        )
    })?;
    let bytes = serde_json::to_vec(stored)
        .map_err(|_| invalid("Cannot encode stored handoff import receipt."))?;
    let temp = parent.join(format!(".tmp-receipt-{}", generate_handoff_id()?));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&temp).map_err(|e| {
        HandoffError::new(
            HandoffRefusal::Failed,
            format!("Cannot create temporary receipt file: {e}"),
        )
    })?;
    let write_res = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_res {
        drop(fs::remove_file(&temp));
        return Err(HandoffError::new(
            HandoffRefusal::Failed,
            format!("Cannot write temporary receipt file: {err}"),
        ));
    }
    if let Err(err) = fs::rename(&temp, path) {
        drop(fs::remove_file(&temp));
        return Err(HandoffError::new(
            HandoffRefusal::Failed,
            format!("Cannot commit receipt file: {err}"),
        ));
    }
    #[cfg(unix)]
    if let Ok(dir) = File::open(parent) {
        drop(dir.sync_all());
    }
    Ok(())
}

fn ensure_git_destination(
    run: &GitRunner,
    cwd: &Path,
    target: &RestoreTarget,
) -> Result<(), HandoffError> {
    orbist_trace::skip!(
        "Git destination validation whose refusal is returned and recorded by the restore caller"
    );
    let git_dir = run.run(
        cwd,
        &["rev-parse", "--git-dir"],
        &GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )?;
    if !git_dir.success() {
        return Err(HandoffError::new(
            HandoffRefusal::UnsupportedWorkspace,
            "Destination is not a Git repository.",
        ));
    }
    if matches!(target, RestoreTarget::InPlace { .. }) {
        let inside = run.run(
            cwd,
            &["rev-parse", "--is-inside-work-tree"],
            &GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )?;
        if !inside.success() || inside.stdout_text()?.trim() != "true" {
            return Err(HandoffError::new(
                HandoffRefusal::UnsupportedWorkspace,
                "In-place restore requires a Git worktree.",
            ));
        }
    }
    Ok(())
}

fn unpack(
    checked: &Hardened,
    cwd: &Path,
    pack: &VerifiedPack,
    policy: &SensitivePathPolicy,
) -> Result<(), HandoffError> {
    orbist_trace::event!("handoff.unpack");
    let manifest = pack.manifest();
    let max_input = format!("--max-input-size={MAX_HANDOFF_PACK_BYTES}");
    checked
        .validate
        .run(
            cwd,
            &[
                "index-pack",
                "--stdin",
                "--fix-thin",
                "--strict",
                &max_input,
            ],
            &GitOptions {
                stdin: Some(pack.bytes()),
                ..Default::default()
            },
        )
        .map_err(|e| invalid(format!("The pack was refused: {}", e.detail)))?;
    let mut oids = vec![manifest.tip.as_str(), manifest.snapshot.as_str()];
    if let Some(staged) = manifest.staged.as_deref() {
        oids.push(staged);
    }
    for oid in &oids {
        if single_line(&checked.validate, cwd, &["cat-file", "-t", oid])? != "commit" {
            return Err(invalid(
                "The pack's tip, staged, or snapshot is not a commit.",
            ));
        }
    }
    if let Some(staged) = manifest.staged.as_deref() {
        if commit_parents(&checked.validate, cwd, staged)? != [manifest.tip.clone()] {
            return Err(invalid(
                "The staged commit must have the tip as its only parent.",
            ));
        }
        if commit_parents(&checked.validate, cwd, &manifest.snapshot)? != [staged.to_owned()] {
            return Err(invalid(
                "The snapshot commit must have the staged commit as its only parent.",
            ));
        }
    } else if commit_parents(&checked.validate, cwd, &manifest.snapshot)? != [manifest.tip.clone()]
    {
        return Err(invalid(
            "The snapshot commit must have the tip as its only parent.",
        ));
    }
    for prerequisite in &manifest.prerequisites {
        if !git_answer(
            &checked.validate,
            cwd,
            &["merge-base", "--is-ancestor", prerequisite, &manifest.tip],
        )? {
            return Err(invalid(
                "A prerequisite is not part of the carried history.",
            ));
        }
    }
    let links = check_range(
        &checked.validate,
        cwd,
        &manifest.snapshot,
        &manifest.prerequisites,
        policy,
    )?;
    check_symlinks(&checked.validate, cwd, &oids, &links)
}

fn admit(
    checked: &Hardened,
    hardened: &Hardened,
    cwd: &Path,
    manifest: &HandoffManifest,
) -> Result<(), HandoffError> {
    orbist_trace::event!("handoff.admit");
    let mut revs = format!("{}\n", manifest.snapshot);
    for prerequisite in &manifest.prerequisites {
        revs.push('^');
        revs.push_str(prerequisite);
        revs.push('\n');
    }
    let out = checked.validate.run(
        cwd,
        &[
            "pack-objects",
            "--stdout",
            "--revs",
            "--thin",
            "--delta-base-offset",
            "-q",
        ],
        &GitOptions {
            stdin: Some(revs.as_bytes()),
            max_stdout: Some(MAX_ADMITTED_PACK_BYTES),
            ..Default::default()
        },
    )?;
    if out.stdout_truncated {
        return Err(HandoffError::new(
            HandoffRefusal::PackTooLarge,
            format!("The carried history packs to more than {MAX_ADMITTED_PACK_BYTES} bytes."),
        ));
    }
    let max_input = format!("--max-input-size={MAX_ADMITTED_PACK_BYTES}");
    hardened.validate.run(
        cwd,
        &[
            "index-pack",
            "--stdin",
            "--fix-thin",
            "--strict",
            &max_input,
        ],
        &GitOptions {
            stdin: Some(&out.stdout_bytes),
            ..Default::default()
        },
    )?;
    Ok(())
}

fn check_new_branch(git: &GitRunner, cwd: &Path, branch: &str) -> Result<(), HandoffError> {
    orbist_trace::skip!(
        "Branch name validation whose refusal is returned and recorded by the restore caller"
    );
    if branch.starts_with('-') || !git_answer(git, cwd, &["check-ref-format", "--branch", branch])?
    {
        return Err(invalid(format!("{branch:?} is not a valid branch name.")));
    }
    let full = format!("refs/heads/{branch}");
    if git_answer(git, cwd, &["show-ref", "--verify", "--quiet", &full])? {
        return Err(invalid(format!("Branch {branch} already exists.")));
    }
    Ok(())
}

fn ensure_clean_checkout(git: &GitRunner, worktree: &Path) -> Result<(), HandoffError> {
    orbist_trace::skip!(
        "Clean checkout validation whose refusal is returned and recorded by the restore caller"
    );
    let top = single_line(git, worktree, &["rev-parse", "--show-toplevel"])?;
    if fs::canonicalize(&top).ok() != fs::canonicalize(worktree).ok() {
        return Err(invalid("Restore in place needs the checkout's top folder."));
    }
    let status = git.run(
        worktree,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=all",
        ],
        &GitOptions::default(),
    )?;
    if !status.stdout_bytes.is_empty() {
        return Err(HandoffError::new(
            HandoffRefusal::DestinationDirty,
            "The destination checkout has changes; commit or stash them, or restore into a fresh worktree.",
        ));
    }
    Ok(())
}

fn commit_parents(git: &GitRunner, cwd: &Path, oid: &str) -> Result<Vec<String>, HandoffError> {
    orbist_trace::skip!("Git parent lookup for restore validation");
    let out = git
        .run(cwd, &["cat-file", "commit", oid], &GitOptions::default())?
        .stdout_text()?;
    Ok(out
        .lines()
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.strip_prefix("parent "))
        .map(str::to_owned)
        .collect())
}

fn delete_branch(run: &GitRunner, cwd: &Path, branch: &str, tip: &str) -> Result<(), HandoffError> {
    orbist_trace::event!("handoff.branch_deleted");
    let full = format!("refs/heads/{branch}");
    run.run(
        cwd,
        &["update-ref", "-d", &full, tip],
        &GitOptions::default(),
    )?;
    Ok(())
}

fn restore_fresh(
    run: &GitRunner,
    repository: &Path,
    path: &Path,
    branch: &str,
    manifest: &HandoffManifest,
) -> Result<PathBuf, HandoffError> {
    orbist_trace::event!("handoff.restore_fresh");
    let path_arg = path
        .to_str()
        .ok_or_else(|| invalid("Non-UTF-8 worktree path."))?;
    let added = run.run(
        repository,
        &[
            "worktree",
            "add",
            "--no-checkout",
            "-b",
            branch,
            path_arg,
            &manifest.tip,
        ],
        &GitOptions::default(),
    );
    if let Err(error) = added {
        drop(delete_branch(run, repository, branch, &manifest.tip));
        return Err(error);
    }
    let written = (|| -> Result<(), HandoffError> {
        let inner = harden(path, &[])?;
        inner.run.run(
            path,
            &["reset", "--quiet", "--hard", "HEAD"],
            &GitOptions::default(),
        )?;
        write_snapshot(&inner.run, path, manifest, &mut Vec::new())
    })();
    if let Err(mut error) = written {
        let removed = run.run(
            repository,
            &["worktree", "remove", "--force", path_arg],
            &GitOptions::default(),
        );
        let note = match removed {
            Ok(_) => delete_branch(run, repository, branch, &manifest.tip)
                .err()
                .map(|_| format!(" Branch {branch} could not be removed.")),
            Err(_) => Some(format!(
                " The new worktree {} and its branch {branch} could not be removed.",
                path.display()
            )),
        };
        if let Some(note) = note {
            error.detail.push_str(&note);
        }
        return Err(error);
    }
    Ok(path.to_owned())
}

fn restore_in_place(
    run: &GitRunner,
    worktree: &Path,
    branch: &str,
    manifest: &HandoffManifest,
) -> Result<PathBuf, HandoffError> {
    orbist_trace::event!("handoff.restore_in_place");
    let current = run.run(
        worktree,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        &GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )?;
    let previous = if current.success() {
        vec![current.stdout_text()?.trim().to_owned()]
    } else {
        let head = single_line(run, worktree, &["rev-parse", "--verify", "HEAD^{commit}"])?;
        vec!["--detach".to_owned(), head]
    };
    run.run(
        worktree,
        &[
            "switch",
            "--no-overwrite-ignore",
            "--no-track",
            "-c",
            branch,
            &manifest.tip,
        ],
        &GitOptions::default(),
    )?;
    let mut added = Vec::new();
    let written = (|| -> Result<(), HandoffError> {
        let inner = harden(worktree, &[])?;
        write_snapshot(&inner.run, worktree, manifest, &mut added)
    })();
    if let Err(mut error) = written {
        if let Err(note) = rollback_in_place(run, worktree, branch, manifest, &previous, &added) {
            error.detail.push_str(&note);
        }
        return Err(error);
    }
    Ok(worktree.to_owned())
}

fn rollback_in_place(
    run: &GitRunner,
    worktree: &Path,
    branch: &str,
    manifest: &HandoffManifest,
    previous: &[String],
    added: &[String],
) -> Result<(), String> {
    orbist_trace::event!("handoff.rollback_in_place");
    for path in added {
        drop(fs::remove_file(worktree.join(path)));
    }
    let now = harden(worktree, &[])
        .map_err(|e| format!(" The checkout stays on branch {branch}: {}", e.detail))?;
    now.run
        .run(
            worktree,
            &["reset", "--quiet", "--hard", "HEAD"],
            &GitOptions::default(),
        )
        .map_err(|e| format!(" The checkout stays on branch {branch}: {}", e.detail))?;
    let mut args = vec!["switch", "--discard-changes"];
    args.extend(previous.iter().map(String::as_str));
    now.run
        .run(worktree, &args, &GitOptions::default())
        .map_err(|e| format!(" The checkout stays on branch {branch}: {}", e.detail))?;
    let full = format!("refs/heads/{branch}");
    let head = run
        .run(
            worktree,
            &["symbolic-ref", "--quiet", "HEAD"],
            &GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .map_err(|e| format!(" {}", e.detail))?;
    if head.stdout_text().is_ok_and(|s| s.trim() == full) {
        return Err(format!(" The checkout stays on branch {branch}."));
    }
    delete_branch(run, worktree, branch, &manifest.tip)
        .map_err(|_| format!(" Branch {branch} could not be removed."))
}

fn diff_entries(
    git: &GitRunner,
    cwd: &Path,
    base: &str,
    commit: &str,
) -> Result<Vec<DiffEntry>, HandoffError> {
    orbist_trace::skip!("Parses the git diff listing for restore; contents are not traced");
    let diff = git.run(
        cwd,
        &[
            "diff",
            "--raw",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-abbrev",
            base,
            commit,
            "--",
        ],
        &GitOptions::default(),
    )?;
    parse_diff(&diff.stdout_bytes)
}

fn write_snapshot(
    run: &GitRunner,
    worktree: &Path,
    manifest: &HandoffManifest,
    added: &mut Vec<String>,
) -> Result<(), HandoffError> {
    orbist_trace::skip!("Writes snapshot files during restore_in_place, which records the restore");
    let entries = diff_entries(run, worktree, &manifest.tip, &manifest.snapshot)?;
    for entry in entries.iter().filter(|e| e.added) {
        let parts: Vec<&str> = entry.path.split('/').collect();
        let mut at = worktree.to_path_buf();
        for (i, part) in parts.iter().enumerate() {
            at.push(part);
            match fs::symlink_metadata(&at) {
                Ok(meta) if i + 1 == parts.len() || !meta.is_dir() => {
                    return Err(HandoffError::new(
                        HandoffRefusal::DestinationDirty,
                        format!(
                            "{} already exists in the destination; the handoff does not overwrite it.",
                            parts[..=i].join("/")
                        ),
                    ));
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    added.extend(entries.iter().filter(|e| e.added).map(|e| e.path.clone()));
    if let Some(staged) = manifest.staged.as_deref() {
        run.run(
            worktree,
            &["read-tree", "--reset", staged],
            &GitOptions::default(),
        )?;
    }
    let present: Vec<&DiffEntry> = entries.iter().filter(|e| e.mode != "000000").collect();
    if !present.is_empty() {
        let mut stdin = String::new();
        for entry in &present {
            stdin.push_str(&entry.path);
            stdin.push('\0');
        }
        let source = format!("--source={}", manifest.snapshot);
        run.run(
            worktree,
            &[
                "--literal-pathspecs",
                "restore",
                &source,
                "--worktree",
                "--ignore-skip-worktree-bits",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            &GitOptions {
                stdin: Some(stdin.as_bytes()),
                ..Default::default()
            },
        )?;
    }
    for entry in entries.iter().filter(|e| e.mode == "000000") {
        let path = worktree.join(&entry.path);
        if fs::symlink_metadata(&path).is_ok() {
            fs::remove_file(&path).map_err(|e| {
                HandoffError::new(
                    HandoffRefusal::Failed,
                    format!("Cannot remove deleted path {}: {e}", entry.path),
                )
            })?;
        }
    }
    verify_materialized(run, worktree, &entries)?;
    let expected_index = manifest.staged.as_deref().unwrap_or(&manifest.tip);
    let expected_tree = single_line(
        run,
        worktree,
        &[
            "rev-parse",
            "--verify",
            &format!("{expected_index}^{{tree}}"),
        ],
    )?;
    let actual_tree = single_line(run, worktree, &["write-tree"])?;
    if actual_tree != expected_tree {
        return Err(invalid("Restored index does not match staged snapshot."));
    }
    Ok(())
}

fn verify_materialized(
    git: &GitRunner,
    cwd: &Path,
    entries: &[DiffEntry],
) -> Result<(), HandoffError> {
    orbist_trace::skip!("Hash verification of restored files; restore callers record the outcome");
    let files: Vec<_> = entries
        .iter()
        .filter(|e| e.mode == "100644" || e.mode == "100755")
        .collect();
    for batch in files.chunks(HASH_BATCH) {
        let mut args = vec!["hash-object", "--"];
        args.extend(batch.iter().map(|e| e.path.as_str()));
        let text = git.run(cwd, &args, &GitOptions::default())?.stdout_text()?;
        if !text.ends_with('\n') {
            return Err(invalid("Incomplete hash output."));
        }
        let hashes: Vec<_> = text.lines().collect();
        if hashes.len() != batch.len() {
            return Err(invalid("Unexpected hash output count."));
        }
        for (entry, hash) in batch.iter().zip(hashes) {
            let metadata = fs::symlink_metadata(cwd.join(&entry.path))
                .map_err(|e| invalid(format!("Cannot inspect {}: {e}", entry.path)))?;
            if !metadata.file_type().is_file() || hash != entry.oid {
                return Err(invalid(format!("{} does not match snapshot.", entry.path)));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if (metadata.permissions().mode() & 0o111 != 0) != (entry.mode == "100755") {
                    return Err(invalid(format!(
                        "{} has the wrong executable bits.",
                        entry.path
                    )));
                }
            }
        }
    }
    for entry in entries {
        let path = cwd.join(&entry.path);
        match entry.mode.as_str() {
            "000000" => match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(invalid(format!("Cannot inspect {}: {e}", entry.path))),
                Ok(_) => return Err(invalid(format!("{} should be deleted.", entry.path))),
            },
            "120000" => {
                let link = fs::read_link(&path)
                    .map_err(|e| invalid(format!("Cannot read link {}: {e}", entry.path)))?;
                let expected = git
                    .run(
                        cwd,
                        &["cat-file", "blob", &entry.oid],
                        &GitOptions::default(),
                    )?
                    .stdout_bytes;
                #[cfg(unix)]
                let actual = {
                    use std::os::unix::ffi::OsStrExt;
                    link.as_os_str().as_bytes().to_vec()
                };
                #[cfg(not(unix))]
                let actual = link
                    .to_str()
                    .ok_or_else(|| invalid("Invalid symlink target."))?
                    .as_bytes()
                    .to_vec();
                if actual != expected {
                    return Err(invalid(format!(
                        "{} has the wrong link target.",
                        entry.path
                    )));
                }
            }
            "100644" | "100755" => {}
            _ => return Err(invalid(format!("Unsupported mode for {}.", entry.path))),
        }
    }
    Ok(())
}
