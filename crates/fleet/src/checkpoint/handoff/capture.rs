use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use orbist_remote::handoff::{HandoffError, HandoffRefusal, generate_handoff_id};

use super::hardening::{GitOptions, GitRunner};
use super::{invalid, single_line};

const PATH_CAP: usize = 16 * 1024 * 1024;

struct TempIndex(PathBuf);

impl Drop for TempIndex {
    fn drop(&mut self) {
        orbist_trace::skip!("Drop-time removal of a temporary index file");
        drop(fs::remove_file(&self.0));
        let mut lock = self.0.as_os_str().to_os_string();
        lock.push(".lock");
        drop(fs::remove_file(PathBuf::from(lock)));
    }
}

pub(super) struct CapturedSnapshot {
    pub(super) base_commit: String,
    pub(super) staged_commit: Option<String>,
    pub(super) snapshot_commit: String,
    refs: Vec<(String, String)>,
    git: GitRunner,
    root: PathBuf,
    armed: bool,
}

impl CapturedSnapshot {
    pub(super) fn cleanup(&mut self) -> Result<(), HandoffError> {
        orbist_trace::event!("handoff.snapshot_cleanup");
        if !self.armed {
            return Ok(());
        }
        self.armed = false;
        let mut first_err = None;
        for (ref_name, oid) in &self.refs {
            if let Err(err) = self.git.run(
                &self.root,
                &["update-ref", "-d", ref_name, oid],
                &GitOptions::default(),
            ) && first_err.is_none()
            {
                first_err = Some(err);
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

impl Drop for CapturedSnapshot {
    fn drop(&mut self) {
        orbist_trace::skip!("Drop-time cleanup that delegates to cleanup, which records it");
        if self.armed {
            drop(self.cleanup());
        }
    }
}

fn unsupported(detail: impl Into<String>) -> HandoffError {
    orbist_trace::skip!("Pure error constructor");
    HandoffError::new(HandoffRefusal::UnsupportedWorkspace, detail)
}

fn records(bytes: &[u8]) -> Result<Vec<String>, HandoffError> {
    orbist_trace::skip!("Pure parser of a NUL separated path list");
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.last() != Some(&0) {
        return Err(invalid("Git returned an incomplete path list."));
    }
    bytes[..bytes.len() - 1]
        .split(|b| *b == 0)
        .map(|p| {
            let p = std::str::from_utf8(p).map_err(|_| invalid("Non-UTF-8 path in snapshot."))?;
            if p.is_empty() {
                return Err(invalid("Empty path in snapshot."));
            }
            Ok(p.to_owned())
        })
        .collect()
}

fn verify_tree_entries(git: &GitRunner, root: &Path, tree: &str) -> Result<(), HandoffError> {
    orbist_trace::skip!(
        "Git verification whose refusal is returned and recorded by capture_snapshot"
    );
    let listing = git.run(
        root,
        &["ls-tree", "-r", "-z", tree],
        &GitOptions {
            max_stdout: Some(PATH_CAP),
            ..Default::default()
        },
    )?;
    if listing.stdout_truncated {
        return Err(HandoffError::new(
            HandoffRefusal::PackTooLarge,
            "Repository tree listing exceeds handoff path cap.",
        ));
    }
    for entry in records(&listing.stdout_bytes)? {
        let (meta, path) = entry
            .split_once('\t')
            .ok_or_else(|| invalid("Invalid tree entry."))?;
        if meta.starts_with("160000 ") {
            return Err(HandoffError::new(
                HandoffRefusal::Submodule,
                format!("Gitlinks or submodules cannot be transferred: {path}."),
            ));
        }
        if !meta.starts_with("100644 blob ")
            && !meta.starts_with("100755 blob ")
            && !meta.starts_with("120000 blob ")
        {
            return Err(invalid("Invalid tree entry mode."));
        }
        if path.is_empty() {
            return Err(invalid("Empty tree path."));
        }
    }
    Ok(())
}

fn identity_env() -> Vec<(String, String)> {
    orbist_trace::skip!("Pure identity environment constants for temporary commits");
    vec![
        ("GIT_AUTHOR_NAME".to_owned(), "Orbist".to_owned()),
        (
            "GIT_AUTHOR_EMAIL".to_owned(),
            "handoff@orbist.invalid".to_owned(),
        ),
        ("GIT_COMMITTER_NAME".to_owned(), "Orbist".to_owned()),
        (
            "GIT_COMMITTER_EMAIL".to_owned(),
            "handoff@orbist.invalid".to_owned(),
        ),
    ]
}

fn ensure_supported_worktree(
    git: &GitRunner,
    source: &Path,
) -> Result<(PathBuf, String, String), HandoffError> {
    orbist_trace::skip!(
        "Git inspection whose refusal is returned and recorded by capture_snapshot"
    );
    let inside = git.run(
        source,
        &["rev-parse", "--is-inside-work-tree"],
        &GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )?;
    if !inside.success() || inside.stdout_text()?.trim() != "true" {
        return Err(unsupported(
            "Only Git worktrees are supported for handoff transfers.",
        ));
    }
    let bare = single_line(git, source, &["rev-parse", "--is-bare-repository"])?;
    if bare == "true" {
        return Err(unsupported(
            "Bare repositories cannot be exported for handoff.",
        ));
    }
    let top = single_line(git, source, &["rev-parse", "--show-toplevel"])?;
    let root = fs::canonicalize(&top)
        .map_err(|e| invalid(format!("Cannot resolve repository root: {e}")))?;
    if fs::canonicalize(source).map_err(|e| invalid(e.to_string()))? != root {
        return Err(unsupported("Select the root of a Git worktree."));
    }
    let head_out = git.run(
        &root,
        &["rev-parse", "--verify", "HEAD^{commit}"],
        &GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )?;
    if !head_out.success() {
        return Err(unsupported(
            "Repository has no HEAD commit yet; make an initial commit first.",
        ));
    }
    let head = head_out.stdout_text()?.trim().to_owned();
    let common = single_line(
        git,
        &root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let sparse = git.run(
        &root,
        &["config", "--bool", "core.sparseCheckout"],
        &GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )?;
    if sparse.success() && sparse.stdout_text()?.trim() == "true" {
        return Err(unsupported(
            "Sparse checkouts are not supported for handoff transfers.",
        ));
    }
    if !sparse.success() && sparse.exit_code != Some(1) {
        return Err(invalid("Cannot determine sparse checkout configuration."));
    }
    let unmerged = git.run(&root, &["ls-files", "-u", "-z"], &GitOptions::default())?;
    if !records(&unmerged.stdout_bytes)?.is_empty() {
        return Err(unsupported("Unmerged index entries cannot be transferred."));
    }
    let indexed = git.run(
        &root,
        &["ls-files", "--stage", "-z"],
        &GitOptions {
            max_stdout: Some(PATH_CAP),
            ..Default::default()
        },
    )?;
    if indexed.stdout_truncated {
        return Err(HandoffError::new(
            HandoffRefusal::PackTooLarge,
            "Index listing exceeds handoff path cap.",
        ));
    }
    for entry in records(&indexed.stdout_bytes)? {
        let (meta, path) = entry
            .split_once('\t')
            .ok_or_else(|| invalid("Invalid index entry."))?;
        if path.is_empty() || meta.starts_with("160000 ") {
            return Err(HandoffError::new(
                HandoffRefusal::Submodule,
                "Gitlinks or submodules cannot be transferred.",
            ));
        }
    }
    Ok((root, head, common))
}

fn write_worktree_tree(
    git: &GitRunner,
    root: &Path,
    head: &str,
    common: &str,
) -> Result<String, HandoffError> {
    orbist_trace::skip!(
        "Builds the snapshot tree through git; capture_snapshot records the result"
    );
    let additions = git.run(
        root,
        &[
            "diff",
            "--cached",
            "--no-renames",
            "--name-only",
            "--diff-filter=A",
            "-z",
            head,
            "--",
        ],
        &GitOptions {
            max_stdout: Some(PATH_CAP),
            ..Default::default()
        },
    )?;
    let deleted = git.run(
        root,
        &["ls-files", "--deleted", "-z"],
        &GitOptions {
            max_stdout: Some(PATH_CAP),
            ..Default::default()
        },
    )?;
    let deleted: HashSet<String> = records(&deleted.stdout_bytes)?.into_iter().collect();
    let additions: Vec<String> = records(&additions.stdout_bytes)?
        .into_iter()
        .filter(|p| !deleted.contains(p))
        .collect();

    let id = generate_handoff_id()?;
    let temp = TempIndex(Path::new(common).join(format!("orbist-handoff-index-{id}")));
    let index = temp
        .0
        .to_str()
        .ok_or_else(|| invalid("Non-UTF-8 temporary index path."))?
        .to_owned();
    let mut env = identity_env();
    env.push(("GIT_INDEX_FILE".to_owned(), index));
    let cfg = [
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.splitIndex=false",
        "-c",
        "splitIndex.sharedIndexExpire=never",
    ];
    let mut read_args = cfg.to_vec();
    read_args.extend(["read-tree", "--reset", head]);
    git.run(
        root,
        &read_args,
        &GitOptions {
            extra_env: &env,
            ..Default::default()
        },
    )?;
    if !additions.is_empty() {
        let mut add_args = vec!["--literal-pathspecs"];
        add_args.extend(cfg);
        add_args.extend(["add", "-f", "--pathspec-from-file=-", "--pathspec-file-nul"]);
        let input = format!("{}\0", additions.join("\0"));
        git.run(
            root,
            &add_args,
            &GitOptions {
                stdin: Some(input.as_bytes()),
                extra_env: &env,
                ..Default::default()
            },
        )?;
    }
    let mut add_all = cfg.to_vec();
    add_all.extend(["add", "-A", "--", "."]);
    git.run(
        root,
        &add_all,
        &GitOptions {
            extra_env: &env,
            ..Default::default()
        },
    )?;
    let mut write_args = cfg.to_vec();
    write_args.push("write-tree");
    let out = git.run(
        root,
        &write_args,
        &GitOptions {
            extra_env: &env,
            ..Default::default()
        },
    )?;
    let tree = out.stdout_text()?.trim().to_owned();
    if tree.is_empty() {
        return Err(invalid("Git returned an empty worktree tree."));
    }
    Ok(tree)
}

pub(super) fn capture_snapshot(
    git: &GitRunner,
    source: &Path,
) -> Result<CapturedSnapshot, HandoffError> {
    orbist_trace::event!("handoff.capture_started");
    let (root, head, common) = ensure_supported_worktree(git, source)?;
    let head_tree = single_line(git, &root, &["rev-parse", "--verify", "HEAD^{tree}"])?;
    let staged_tree = single_line(git, &root, &["write-tree"])?;
    let env = identity_env();

    let mut refs = Vec::new();
    let staged_commit = if staged_tree == head_tree {
        None
    } else {
        verify_tree_entries(git, &root, &staged_tree)?;
        let ref_name = format!("refs/orbist/handoff-staged-{}", generate_handoff_id()?);
        let msg = format!("orbist staged snapshot ref={ref_name}");
        let out = git.run(
            &root,
            &["commit-tree", &staged_tree, "-p", &head, "-m", &msg],
            &GitOptions {
                extra_env: &env,
                ..Default::default()
            },
        )?;
        let oid = out.stdout_text()?.trim().to_owned();
        refs.push((ref_name, oid.clone()));
        Some(oid)
    };

    let worktree_tree = write_worktree_tree(git, &root, &head, &common)?;
    verify_tree_entries(git, &root, &worktree_tree)?;
    let parent = staged_commit.as_deref().unwrap_or(&head);
    let snap_ref = format!("refs/orbist/handoff-snap-{}", generate_handoff_id()?);
    let snap_msg = format!("orbist worktree snapshot ref={snap_ref}");
    let snap_out = git.run(
        &root,
        &["commit-tree", &worktree_tree, "-p", parent, "-m", &snap_msg],
        &GitOptions {
            extra_env: &env,
            ..Default::default()
        },
    )?;
    let snapshot_commit = snap_out.stdout_text()?.trim().to_owned();
    refs.push((snap_ref, snapshot_commit.clone()));

    let current = single_line(git, &root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    if current != head {
        return Err(invalid("HEAD changed during handoff snapshot."));
    }

    let mut transaction = format!("start\nverify HEAD {head}\n");
    for (ref_name, oid) in &refs {
        transaction.push_str("create ");
        transaction.push_str(ref_name);
        transaction.push(' ');
        transaction.push_str(oid);
        transaction.push('\n');
    }
    transaction.push_str("prepare\ncommit\n");

    let snapshot = CapturedSnapshot {
        base_commit: head,
        staged_commit,
        snapshot_commit,
        refs,
        git: git.clone(),
        root: root.clone(),
        armed: true,
    };
    git.run(
        &root,
        &["update-ref", "--stdin"],
        &GitOptions {
            stdin: Some(transaction.as_bytes()),
            ..Default::default()
        },
    )?;
    Ok(snapshot)
}

pub fn verify_checkout(
    source: &Path,
    manifest: &super::HandoffManifest,
) -> Result<(), HandoffError> {
    orbist_trace::event!("handoff.checkout_verified");
    manifest.validate()?;
    let hardened = super::hardening::harden(source, &[])?;
    super::validate::refuse_filtered_paths(&hardened, source)?;
    let git = &hardened.run;
    let (root, head, common) = ensure_supported_worktree(git, source)?;
    let tree = |id: &str| {
        single_line(
            git,
            &root,
            &["rev-parse", "--verify", &format!("{id}^{{tree}}")],
        )
    };
    if head != manifest.tip
        || single_line(git, &root, &["write-tree"])?
            != tree(manifest.staged.as_ref().unwrap_or(&manifest.tip))?
        || write_worktree_tree(git, &root, &head, &common)? != tree(&manifest.snapshot)?
    {
        return Err(HandoffError::new(
            HandoffRefusal::DestinationDirty,
            "The checkout changed after the handoff snapshot.",
        ));
    }
    Ok(())
}
