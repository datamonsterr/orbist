use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use super::sanitize::{VaultCatalog, contains_secret_pattern, plain, sanitize_value_checked};
use super::{DeviceId, InventoryError, InventoryItem, InventoryView, Tombstone};

const MESSAGE: &str = "Update sanitized machine inventory";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InventorySnapshot {
    device: DeviceId,
    items: Vec<InventoryItem>,
    tombstones: Vec<Tombstone>,
}

impl InventorySnapshot {
    fn encode(&self, vault: &VaultCatalog) -> Result<String, InventoryError> {
        DeviceId::new(self.device.as_str())?;
        for item in &self.items {
            sanitize_value_checked(&item.value, vault)?;
        }
        for id in self
            .items
            .iter()
            .map(|i| &i.id)
            .chain(self.tombstones.iter().map(|t| &t.id))
        {
            if !id.key.split(':').all(plain) {
                return Err(InventoryError::SecretDetected);
            }
        }
        if self
            .tombstones
            .iter()
            .any(|t| t.reason != "forgotten by owner")
        {
            return Err(InventoryError::SecretDetected);
        }
        let payload =
            serde_json::to_string_pretty(self).map_err(|_| InventoryError::SecretDetected)?;
        if contains_secret_pattern(&payload, vault) {
            return Err(InventoryError::SecretDetected);
        }
        Ok(payload)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CommitId(String);

impl CommitId {
    pub fn new(value: impl Into<String>) -> Result<Self, InventoryError> {
        let value = value.into();
        if value.is_empty() || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(InventoryError::InvalidInput("invalid commit id".to_owned()));
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitOutcome {
    Committed(CommitId),
    Unchanged(CommitId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteKind {
    PrivateGitHub,
    ExistingPrivate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDestination {
    pub name: String,
    pub url: String,
    pub branch: String,
    pub kind: RemoteKind,
    pub is_private: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutgoingCommit {
    pub id: CommitId,
    pub message: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutgoingReview {
    pub destination: RemoteDestination,
    pub head: CommitId,
    pub commits: Vec<OutgoingCommit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushOptIn {
    pub destination: RemoteDestination,
    pub reviewed_head: CommitId,
    pub approved: bool,
}

#[derive(Debug, Clone)]
pub struct GitInventory {
    root: PathBuf,
    prefix: String,
}

impl GitInventory {
    pub fn init_local(root: &Path, prefix: &str) -> Result<Self, InventoryError> {
        let normalized_prefix = normalize_prefix(prefix)?;
        std::fs::create_dir_all(root).map_err(|err| InventoryError::Io(err.to_string()))?;
        let _ = run_git(root, &["init", "-b", "main"], None, None)?;
        Ok(Self {
            root: root.to_path_buf(),
            prefix: normalized_prefix,
        })
    }

    pub fn open_existing(root: &Path, prefix: &str) -> Result<Self, InventoryError> {
        let normalized_prefix = normalize_prefix(prefix)?;
        let _ = run_git(root, &["rev-parse", "--git-dir"], None, None)?;
        Ok(Self {
            root: root.to_path_buf(),
            prefix: normalized_prefix,
        })
    }

    pub fn head_commit(&self) -> Result<Option<CommitId>, InventoryError> {
        match run_git(&self.root, &["rev-parse", "--verify", "HEAD"], None, None) {
            Ok(oid) if !oid.is_empty() => Ok(Some(CommitId::new(oid)?)),
            Ok(_) | Err(_) => Ok(None),
        }
    }

    pub fn commit_view(
        &self,
        view: &InventoryView,
        expected_base: Option<&str>,
        message: &str,
    ) -> Result<CommitOutcome, InventoryError> {
        self.commit_view_with_vault(view, &VaultCatalog::default(), expected_base, message)
    }

    pub fn commit_view_with_vault(
        &self,
        view: &InventoryView,
        vault: &VaultCatalog,
        expected_base: Option<&str>,
        _message: &str,
    ) -> Result<CommitOutcome, InventoryError> {
        let payload = InventorySnapshot {
            device: view.device.clone(),
            items: view.items.values().cloned().collect(),
            tombstones: view.tombstones.values().cloned().collect(),
        }
        .encode(vault)?;
        let current_head = self.head_commit()?;
        let actual_str = current_head.as_ref().map(|id| id.as_str().to_owned());
        let expected_owned = expected_base.map(ToOwned::to_owned);
        if expected_owned != actual_str {
            return Err(InventoryError::BaseMismatch {
                expected: expected_owned,
                actual: actual_str,
            });
        }

        let head_ref = run_git(&self.root, &["symbolic-ref", "HEAD"], None, None)?;
        let rel_path = format!("{}/{}.json", self.prefix, view.device.as_str());

        let target_file =
            crate::setup::ensure_inside_workspace(&self.root, Path::new(&rel_path))
                .map_err(|_| InventoryError::InvalidInput("unsafe inventory path".into()))?;
        let temp_index = NamedTempFile::new().map_err(|err| InventoryError::Io(err.to_string()))?;
        let index_path = temp_index.path().to_path_buf();
        std::fs::remove_file(&index_path).map_err(|err| InventoryError::Io(err.to_string()))?;

        if let Some(head) = &current_head {
            let _ = run_git(
                &self.root,
                &["read-tree", head.as_str()],
                Some(&index_path),
                None,
            )?;
        }

        let blob_oid = run_git(
            &self.root,
            &["hash-object", "-w", "--stdin"],
            Some(&index_path),
            Some(payload.as_bytes()),
        )?;
        let cacheinfo = format!("100644,{blob_oid},{rel_path}");
        let _ = run_git(
            &self.root,
            &["update-index", "--add", "--cacheinfo", &cacheinfo],
            Some(&index_path),
            None,
        )?;
        let new_tree = run_git(&self.root, &["write-tree"], Some(&index_path), None)?;
        if index_path.exists() {
            std::fs::remove_file(&index_path).map_err(|err| InventoryError::Io(err.to_string()))?;
        }

        if let Some(head) = &current_head {
            let head_tree = run_git(
                &self.root,
                &["rev-parse", &format!("{}^{{tree}}", head.as_str())],
                None,
                None,
            )?;
            if new_tree == head_tree {
                return Ok(CommitOutcome::Unchanged(head.clone()));
            }
        }

        let mut args = vec!["commit-tree", &new_tree, "-m", MESSAGE];
        if let Some(head) = &current_head {
            args.extend(["-p", head.as_str()]);
        }
        let new_commit = run_git(&self.root, &args, None, None)?;
        let previous = current_head.as_ref().map_or("", CommitId::as_str);
        run_git(
            &self.root,
            &["update-ref", &head_ref, &new_commit, previous],
            None,
            None,
        )?;
        let parent = target_file
            .parent()
            .ok_or_else(|| InventoryError::InvalidInput("invalid path".into()))?;
        std::fs::create_dir_all(parent).map_err(|err| InventoryError::Io(err.to_string()))?;
        let mut staged =
            NamedTempFile::new_in(parent).map_err(|err| InventoryError::Io(err.to_string()))?;
        staged
            .write_all(payload.as_bytes())
            .map_err(|err| InventoryError::Io(err.to_string()))?;
        staged
            .persist(&target_file)
            .map_err(|err| InventoryError::Io(err.error.to_string()))?;
        let _ = run_git(
            &self.root,
            &["update-index", "--add", "--cacheinfo", &cacheinfo],
            None,
            None,
        )?;

        Ok(CommitOutcome::Committed(CommitId::new(new_commit)?))
    }

    pub fn review_outgoing(
        &self,
        destination: &RemoteDestination,
        vault: &VaultCatalog,
    ) -> Result<OutgoingReview, InventoryError> {
        self.verify_remote_destination(destination)?;
        let head = self
            .head_commit()?
            .ok_or_else(|| InventoryError::InvalidInput("no local commits to push".to_owned()))?;
        let remote_tip = self.remote_branch_tip(destination)?;

        let range = if let Some(tip) = &remote_tip {
            format!("{tip}..{}", head.as_str())
        } else {
            head.as_str().to_owned()
        };

        let rev_list = if let Some(tip) = &remote_tip {
            let is_ancestor = Command::new("git")
                .current_dir(&self.root)
                .args(["merge-base", "--is-ancestor", tip.as_str(), head.as_str()])
                .output()
                .map_err(|err| InventoryError::Io(err.to_string()))?;
            if !is_ancestor.status.success() {
                return Err(InventoryError::NonFastForward);
            }
            run_git(&self.root, &["rev-list", "--reverse", &range], None, None)?
        } else {
            run_git(&self.root, &["rev-list", "--reverse", &range], None, None)?
        };

        let mut commits = Vec::new();
        let mut unrelated = Vec::new();
        let prefix_slash = format!("{}/", self.prefix);

        for oid in rev_list.lines().filter(|line| !line.is_empty()) {
            let message = run_git(&self.root, &["show", "-s", "--format=%B", oid], None, None)?;
            if message != MESSAGE || contains_secret_pattern(&message, vault) {
                return Err(InventoryError::SecretDetected);
            }
            let files_raw = run_git(
                &self.root,
                &[
                    "diff-tree",
                    "--root",
                    "--no-commit-id",
                    "--name-only",
                    "-r",
                    oid,
                ],
                None,
                None,
            )?;
            let paths: Vec<String> = files_raw
                .lines()
                .filter(|line| !line.is_empty())
                .map(ToOwned::to_owned)
                .collect();

            if paths.is_empty() || paths.iter().any(|path| !path.starts_with(&prefix_slash)) {
                unrelated.push(oid.to_owned());
            }

            for path in &paths {
                let spec = format!("{oid}:{path}");
                let blob = run_git(&self.root, &["show", &spec], None, None)?;
                let snapshot: InventorySnapshot =
                    serde_json::from_str(&blob).map_err(|_| InventoryError::SecretDetected)?;
                if snapshot.encode(vault)? != blob
                    || *path != format!("{prefix_slash}{}.json", snapshot.device.as_str())
                {
                    return Err(InventoryError::SecretDetected);
                }
            }

            commits.push(OutgoingCommit {
                id: CommitId::new(oid)?,
                message,
                paths,
            });
        }

        if !unrelated.is_empty() {
            return Err(InventoryError::UnrelatedCommits(unrelated));
        }

        Ok(OutgoingReview {
            destination: destination.clone(),
            head,
            commits,
        })
    }

    pub fn push_guarded(
        &self,
        opt_in: &PushOptIn,
        vault: &VaultCatalog,
    ) -> Result<(), InventoryError> {
        if !opt_in.approved {
            return Err(InventoryError::PushDenied);
        }
        let review = self.review_outgoing(&opt_in.destination, vault)?;
        if review.head != opt_in.reviewed_head {
            return Err(InventoryError::ReviewRequired);
        }

        let refspec = format!(
            "{}:refs/heads/{}",
            review.head.as_str(),
            opt_in.destination.branch
        );
        let output = Command::new("git")
            .current_dir(&self.root)
            .args([
                "push",
                "--no-follow-tags",
                "--",
                &opt_in.destination.url,
                &refspec,
            ])
            .output()
            .map_err(|err| InventoryError::Io(err.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("non-fast-forward")
                || stderr.contains("fetch first")
                || stderr.contains("rejected")
            {
                return Err(InventoryError::NonFastForward);
            }
            return Err(InventoryError::GitFailed("push refused".into()));
        }
        Ok(())
    }

    fn verify_remote_destination(
        &self,
        destination: &RemoteDestination,
    ) -> Result<(), InventoryError> {
        if !destination.is_private
            || destination.name.starts_with('-')
            || !plain(&destination.name)
            || !plain(&destination.branch)
            || destination.url.is_empty()
            || destination.url.starts_with('-')
            || destination.url.chars().any(char::is_control)
        {
            return Err(InventoryError::DestinationNotPrivate);
        }
        let actual_url = run_git(
            &self.root,
            &["remote", "get-url", &destination.name],
            None,
            None,
        )?;
        let push_url = run_git(
            &self.root,
            &["remote", "get-url", "--push", "--all", &destination.name],
            None,
            None,
        )?;
        if actual_url != destination.url || push_url != destination.url {
            return Err(InventoryError::RemoteChanged {});
        }
        Ok(())
    }

    fn remote_branch_tip(
        &self,
        destination: &RemoteDestination,
    ) -> Result<Option<String>, InventoryError> {
        let ref_name = format!("refs/heads/{}", destination.branch);
        let output = run_git(
            &self.root,
            &["ls-remote", &destination.name, &ref_name],
            None,
            None,
        )?;
        let tip = output
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().next())
            .map(ToOwned::to_owned);
        Ok(tip)
    }
}

fn normalize_prefix(prefix: &str) -> Result<String, InventoryError> {
    let trimmed = prefix.trim().trim_matches('/');
    if trimmed.is_empty()
        || !trimmed
            .split('/')
            .all(|part| plain(part) && part != "." && !part.eq_ignore_ascii_case(".git"))
        || trimmed.contains("..")
        || trimmed.contains('\\')
        || trimmed.chars().any(char::is_control)
    {
        return Err(InventoryError::InvalidInput(
            "invalid inventory prefix".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

fn run_git(
    dir: &Path,
    args: &[&str],
    index_file: Option<&Path>,
    stdin_bytes: Option<&[u8]>,
) -> Result<String, InventoryError> {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Orbist Inventory")
        .env("GIT_AUTHOR_EMAIL", "inventory@orbist.local")
        .env("GIT_COMMITTER_NAME", "Orbist Inventory")
        .env("GIT_COMMITTER_EMAIL", "inventory@orbist.local");
    if let Some(index) = index_file {
        cmd.env("GIT_INDEX_FILE", index);
    }
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|err| InventoryError::Io(err.to_string()))?;
    if let Some(bytes) = stdin_bytes
        && let Some(mut stdin) = child.stdin.take()
    {
        stdin
            .write_all(bytes)
            .map_err(|err| InventoryError::Io(err.to_string()))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|err| InventoryError::Io(err.to_string()))?;
    if !output.status.success() {
        return Err(InventoryError::GitFailed(
            "inventory operation failed".into(),
        ));
    }
    String::from_utf8(output.stdout)
        .map(|s| s.trim().to_owned())
        .map_err(|err| InventoryError::GitFailed(err.to_string()))
}
