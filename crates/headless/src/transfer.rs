use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use orbist_domain::tasks::AttemptRef;
use orbist_fleet::checkpoint::handoff::{
    CaptureRequest, DiskStaging, HandoffChunk, HandoffManifest, ImportRequest, RestoreTarget,
    SensitivePathPolicy, capture_pack, import_pack, repository_haves, staging_root, sweep_expired,
    verify_checkout,
};
use orbist_protocol::workload::{Profile, Transfer};
use orbist_remote::handoff::{HandoffError, is_valid_uuid, safe_path};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Binding {
    attempt: AttemptRef,
    profile: Profile,
    manifest: HandoffManifest,
    restored: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    source: AttemptRef,
    commits: Vec<String>,
    changes: Vec<String>,
}

fn directory(root: &Path, name: &str) -> io::Result<PathBuf> {
    orbist_trace::skip!(
        "directory is a storage helper and its caller records the resulting transition"
    );
    let dir = root.join("worktrees").join(name);
    fs::create_dir_all(&dir)?;
    if !fs::symlink_metadata(&dir)?.is_dir() {
        return Err(io::Error::other("Expected a private handoff directory"));
    }
    let real = dir.canonicalize()?;
    Ok(real
        .to_str()
        .and_then(|path| path.strip_prefix(r"\\?\"))
        .map_or_else(|| real.clone(), PathBuf::from))
}

fn save(path: &Path, body: &impl Serialize) -> io::Result<()> {
    orbist_trace::skip!("save is a storage helper and its caller records the resulting transition");
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing parent"))?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut file, body)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

fn binding_path(root: &Path, id: &str) -> io::Result<PathBuf> {
    orbist_trace::skip!("binding_path is a pure read over its arguments and records nothing");
    if !is_valid_uuid(id) {
        return Err(io::Error::other("Invalid handoff identity"));
    }
    Ok(directory(root, "handoff-receipts")?.join(format!("{id}.json")))
}

fn exported(
    root: &Path,
    id: &str,
    source: &AttemptRef,
    commits: &[String],
    worktree: &Path,
) -> Result<Transfer> {
    orbist_trace::skip!(
        "exported is a storage helper and its caller records the resulting transition"
    );
    let exports = directory(root, "handoff-exports")?;
    let session = exports.join(id);
    let now = SystemTime::now();
    let saved = session.join("source.json");
    if saved.try_exists()? {
        let stage = DiskStaging::resume(&exports, id, now)?;
        let export: Export = serde_json::from_slice(&fs::read(saved)?)?;
        ensure!(
            &export.source == source && export.commits == commits && stage.missing().is_empty(),
            "Changed export"
        );
        verify_checkout(worktree, stage.manifest())?;
        return Ok(Transfer::Manifest {
            manifest: Box::new(stage.manifest().clone()),
            changes: export.changes,
        });
    }
    let policy = SensitivePathPolicy::default();
    let offer = capture_pack(&CaptureRequest {
        source: worktree,
        destination_haves: commits,
        transcript: &[],
        policy: &policy,
    })?;
    let changes = offer.changed_paths();
    ensure!(
        changes.len() <= 256
            && changes.iter().all(|p| p.len() <= 768
                && safe_path(p)
                && !policy.blocks(p)
                && !p.chars().any(char::is_control)),
        "Cannot safely preview all changes"
    );
    let mut manifest = offer.manifest().clone();
    id.clone_into(&mut manifest.handoff_id);
    if session.try_exists()? {
        DiskStaging::resume(&exports, id, now)?.abort()?;
    }
    let mut stage = DiskStaging::open(&exports, manifest.clone(), now)?;
    for i in 0..u32::try_from(offer.chunk_count())? {
        let mut chunk = offer
            .chunk(i)
            .ok_or_else(|| io::Error::other("Missing pack chunk"))?;
        id.clone_into(&mut chunk.handoff_id);
        stage.accept(&chunk, now)?;
    }
    let export = Export {
        source: source.clone(),
        commits: commits.to_vec(),
        changes: changes.to_vec(),
    };
    save(&saved, &export)?;
    Ok(Transfer::Manifest {
        manifest: Box::new(manifest),
        changes: export.changes,
    })
}

fn checkout(root: &Path, binding: &Binding) -> Result<PathBuf> {
    orbist_trace::skip!(
        "checkout is a pure decision or conversion and the caller records the outcome"
    );
    let path = directory(root, "handoff-imports")?.join(&binding.manifest.handoff_id);
    ensure!(
        binding.restored && fs::symlink_metadata(&path)?.is_dir(),
        "No verified worktree"
    );
    verify_checkout(&path, &binding.manifest)?;
    Ok(path)
}

pub(crate) fn imported(
    root: &Path,
    id: &str,
    profile: &Profile,
    attempt: &AttemptRef,
) -> io::Result<PathBuf> {
    orbist_trace::skip!(
        "imported is a storage helper and its caller records the resulting transition"
    );
    let binding: Binding = serde_json::from_slice(&fs::read(binding_path(root, id)?)?)?;
    if binding.manifest.handoff_id != id
        || &binding.profile != profile
        || &binding.attempt != attempt
    {
        return Err(io::Error::other("Handoff belongs to a different order"));
    }
    checkout(root, &binding).map_err(io::Error::other)
}

fn receive(
    root: &Path,
    mut binding: Binding,
    chunk: Option<(u32, &str)>,
    repository: PathBuf,
) -> Result<Transfer> {
    orbist_trace::skip!("Transfer read carrying file contents, so it is not recorded");
    let id = binding.manifest.handoff_id.clone();
    let path = binding_path(root, &id)?;
    let now = SystemTime::now();
    if binding.restored {
        checkout(root, &binding)?;
    } else {
        let mut stage = DiskStaging::open(&staging_root(root), binding.manifest.clone(), now)?;
        if let Some((index, body)) = chunk {
            let i = usize::try_from(index)?;
            let digest = binding
                .manifest
                .chunk_sha256
                .get(i)
                .ok_or_else(|| io::Error::other("Invalid chunk index"))?;
            ensure!(
                body.len() == binding.manifest.chunk_len(i).div_ceil(3) * 4,
                "Invalid chunk size"
            );
            stage.accept(
                &HandoffChunk {
                    handoff_id: id.clone(),
                    index,
                    sha256: digest.clone(),
                    bytes: STANDARD.decode(body)?,
                },
                now,
            )?;
        }
        if let Some(index) = stage.missing().first() {
            return Ok(Transfer::Fetch { id, index: *index });
        }
        let pack = stage.verified(now)?;
        let worktree = directory(root, "handoff-imports")?.join(&id);
        let result = import_pack(
            &pack,
            &ImportRequest {
                key: &id,
                receipt_dir: &directory(root, "handoff-receipts")?,
                target: RestoreTarget::FreshWorktree {
                    repository,
                    path: worktree.clone(),
                    branch: format!("orbist/move-{id}"),
                },
                policy: &SensitivePathPolicy::default(),
            },
        )?;
        ensure!(
            result.receipt.worktree == worktree,
            "Conflicting restore receipt"
        );
        binding.restored = true;
        checkout(root, &binding)?;
        save(&path, &binding)?;
        drop(stage.abort());
    }
    Ok(Transfer::Restored {
        id,
        sha256: binding.manifest.pack_sha256,
    })
}

fn exchange(
    root: &Path,
    message: &Transfer,
    source: impl Fn(&AttemptRef) -> io::Result<PathBuf>,
    repository: impl Fn(&Profile) -> io::Result<PathBuf>,
) -> Result<Transfer> {
    orbist_trace::skip!("Transfer exchange carrying file contents, so it is not recorded");
    match message {
        Transfer::Probe { id, profile } => Ok(Transfer::Have {
            id: id.clone(),
            commits: repository_haves(&repository(profile)?)?,
        }),
        Transfer::Export {
            id,
            source: attempt,
            commits,
        } => exported(root, id, attempt, commits, &source(attempt)?),
        Transfer::Fetch { id, index } => {
            let now = SystemTime::now();
            let exports = directory(root, "handoff-exports")?;
            let stage = DiskStaging::resume(&exports, id, now)?;
            let export: Export =
                serde_json::from_slice(&fs::read(exports.join(id).join("source.json"))?)?;
            if *index == 0 {
                verify_checkout(&source(&export.source)?, stage.manifest())?;
            }
            Ok(Transfer::Chunk {
                id: id.clone(),
                index: *index,
                base64: STANDARD.encode(stage.chunk(*index, now)?),
            })
        }
        Transfer::Import {
            attempt,
            profile,
            manifest,
        } => {
            manifest.validate()?;
            ensure!(
                manifest.transcript.lines.is_empty(),
                "Handoff cannot carry a transcript"
            );
            let repo = repository(profile)?;
            let path = binding_path(root, &manifest.handoff_id)?;
            let mut binding = Binding {
                attempt: attempt.clone(),
                profile: profile.clone(),
                manifest: (**manifest).clone(),
                restored: false,
            };
            if path.try_exists()? {
                let known: Binding = serde_json::from_slice(&fs::read(&path)?)?;
                binding.restored = known.restored;
                ensure!(binding == known, "Conflicting import");
            } else {
                save(&path, &binding)?;
            }
            receive(root, binding, None, repo)
        }
        Transfer::Chunk { id, index, base64 } => {
            let binding: Binding = serde_json::from_slice(&fs::read(binding_path(root, id)?)?)?;
            ensure!(&binding.manifest.handoff_id == id, "Wrong transfer");
            let repo = repository(&binding.profile)?;
            receive(root, binding, Some((*index, base64)), repo)
        }
        _ => bail!("Unexpected handoff request"),
    }
}

pub(crate) fn handle(
    root: &Path,
    message: &Transfer,
    source: impl Fn(&AttemptRef) -> io::Result<PathBuf>,
    repository: impl Fn(&Profile) -> io::Result<PathBuf>,
) -> Option<Transfer> {
    orbist_trace::skip!("Transfer request handler carrying file contents, so it is not recorded");
    let id = match message {
        Transfer::Probe { id, .. }
        | Transfer::Export { id, .. }
        | Transfer::Fetch { id, .. }
        | Transfer::Chunk { id, .. } => id,
        Transfer::Import { manifest, .. } => &manifest.handoff_id,
        _ => return None,
    };
    if !is_valid_uuid(id) {
        return None;
    }
    Some(
        exchange(root, message, source, repository).unwrap_or_else(|error| {
            let refused = error.downcast_ref::<HandoffError>();
            Transfer::Blocked {
                id: id.clone(),
                reason: refused
                    .map_or("failed", |err| err.refusal.code())
                    .to_owned(),
                busy: refused.map_or_else(Vec::new, |err| err.busy.clone()),
            }
        }),
    )
}

pub(crate) fn cleanup(root: &Path) -> io::Result<()> {
    orbist_trace::skip!(
        "cleanup is a storage helper and its caller records the resulting transition"
    );
    let now = SystemTime::now();
    sweep_expired(&staging_root(root), now)?;
    sweep_expired(&root.join("worktrees").join("handoff-exports"), now)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbist_domain::tasks::{AttemptId, TaskId};
    use std::process::Command;

    fn git(cwd: &Path, arguments: &[&str]) -> Result<()> {
        let output = Command::new("git")
            .current_dir(cwd)
            .args([
                "-c",
                "user.name=Worker",
                "-c",
                "user.email=worker@example.invalid",
            ])
            .args(arguments)
            .output()?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }

    fn attempt(id: &str) -> AttemptRef {
        AttemptRef {
            task_id: TaskId("paint".to_owned()),
            attempt_id: AttemptId(id.to_owned()),
        }
    }

    fn refused_while_busy(
        root: &Path,
        id: &str,
        chunk: &Transfer,
        send: &impl Fn(&Path, &Transfer) -> io::Result<Transfer>,
    ) -> Result<()> {
        let held = orbist_fleet::checkpoint::checkout::Reservation::turn(
            &root
                .join("worktrees/handoff-imports")
                .join(id)
                .join("nested"),
            "task-42",
        )?;
        assert_eq!(
            send(root, chunk)?,
            Transfer::Blocked {
                id: id.to_owned(),
                reason: "workspace_busy".to_owned(),
                busy: vec!["task-42".to_owned()],
            }
        );
        drop(held);
        Ok(())
    }

    #[test]
    fn verified_restore_before_successor_with_two_lost_replies() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let real = temp.path().canonicalize()?;
        let base = real
            .to_str()
            .and_then(|path| path.strip_prefix(r"\\?\"))
            .map_or_else(|| real.clone(), std::path::PathBuf::from);
        let src = base.join("first");
        let dst = base.join("second");
        fs::create_dir_all(&src)?;
        git(&src, &["init", "-q", "-b", "main"])?;
        fs::write(src.join("file"), "original")?;
        git(&src, &["add", "."])?;
        git(&src, &["commit", "-qm", "base"])?;
        git(
            &base,
            &["clone", "--no-local", "--quiet", "first", "second"],
        )?;
        fs::write(src.join("file"), "staged")?;
        git(&src, &["add", "file"])?;
        fs::write(src.join("file"), "unstaged")?;
        fs::write(src.join("notes"), "untracked")?;
        let b = base.join("b");
        let c = base.join("c");
        let id = orbist_remote::handoff::generate_handoff_id()?;
        let profile = Profile {
            project: 1,
            repository: orbist_engine::work::repository_identity(&dst)?,
            revision: 1,
            driver: "codex".into(),
            account: "system-codex".into(),
            grants: vec![],
        };
        let from = attempt("1");
        let to = attempt("2");
        let send = |root: &Path, frame: &Transfer| {
            handle(root, frame, |_| Ok(src.clone()), |_| Ok(dst.clone()))
                .ok_or_else(|| io::Error::other("Missing reply"))
        };
        let Transfer::Have { commits, .. } = send(
            &c,
            &Transfer::Probe {
                id: id.clone(),
                profile: profile.clone(),
            },
        )?
        else {
            bail!("Expected commits")
        };
        let export = Transfer::Export {
            id: id.clone(),
            source: from.clone(),
            commits,
        };
        let offer = send(&b, &export)?;
        assert_eq!(offer, send(&b, &export)?);
        let Transfer::Manifest { manifest, changes } = offer else {
            bail!("Expected manifest")
        };
        assert_eq!(changes, ["file", "notes"]);
        assert_eq!(manifest.transcript.lines, [] as [String; 0]);
        let transfer = Transfer::Import {
            attempt: to.clone(),
            profile: profile.clone(),
            manifest,
        };
        let request = send(&c, &transfer)?;
        assert_eq!(request, send(&c, &transfer)?);
        let chunk = send(&b, &request)?;
        assert!(imported(&c, &id, &profile, &to).is_err());
        refused_while_busy(&c, &id, &chunk, &send)?;
        let response = send(&c, &chunk)?;
        assert!(
            matches!(response, Transfer::Restored { .. }),
            "{response:?}"
        );
        assert_eq!(send(&c, &chunk)?, response);
        assert_eq!(send(&c, &transfer)?, response);
        assert!(imported(&c, &id, &profile, &from).is_err());
        let mut other = profile.clone();
        other.revision += 1;
        assert!(imported(&c, &id, &other, &to).is_err());
        let path = imported(&c, &id, &profile, &to)?;
        assert_eq!(fs::read_to_string(path.join("file"))?, "unstaged");
        assert_eq!(fs::read_to_string(path.join("notes"))?, "untracked");
        assert_eq!(fs::read_to_string(dst.join("file"))?, "original");
        assert_eq!(fs::read_to_string(src.join("file"))?, "unstaged");
        assert_eq!(
            fs::read_dir(path.parent().ok_or_else(|| io::Error::other("No parent"))?)?.count(),
            1
        );
        fs::write(path.join("file"), "stale")?;
        assert!(imported(&c, &id, &profile, &to).is_err());
        assert!(matches!(send(&c, &chunk)?, Transfer::Blocked { .. }));
        cleanup(&c)?;
        Ok(())
    }
}
