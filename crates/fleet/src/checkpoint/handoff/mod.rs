mod capture;
pub mod hardening;
mod restore;
mod validate;

use std::path::Path;

pub use capture::verify_checkout;
pub use orbist_remote::handoff::{
    DiskStaging, HANDOFF_CHUNK_BYTES, HANDOFF_STAGING_TTL, HandoffChunk, HandoffError,
    HandoffManifest, HandoffRefusal, HandoffStaging, MANIFEST_VERSION, MAX_DESTINATION_HAVES,
    MAX_HANDOFF_COMMITS, MAX_HANDOFF_PACK_BYTES, MAX_TRANSCRIPT_BYTES, MAX_TRANSCRIPT_LINES, Phase,
    Receipt, SensitivePathPolicy, TranscriptSlice, VerifiedPack, generate_handoff_id, hex_valid,
    sha256_hex, staging_root, sweep_expired,
};
pub use restore::{
    ImportOutcome, ImportRequest, RestoreError, RestoreReceipt, RestoreTarget, import_pack,
    restore_pack, restore_pack_except,
};

use hardening::{GitOptions, GitRunner, Hardened, harden};

const MAX_PREREQUISITES: usize = 64;

pub struct PackOffer {
    manifest: HandoffManifest,
    pack: Vec<u8>,
    paths: Vec<String>,
}

impl PackOffer {
    #[must_use]
    pub fn changed_paths(&self) -> &[String] {
        orbist_trace::skip!("Read-only accessor for changed paths");
        &self.paths
    }

    #[must_use]
    pub fn manifest(&self) -> &HandoffManifest {
        orbist_trace::skip!("Read-only manifest accessor");
        &self.manifest
    }

    #[must_use]
    pub fn chunk_count(&self) -> usize {
        orbist_trace::skip!("Read-only chunk count accessor");
        self.manifest.chunk_count()
    }

    #[must_use]
    pub fn pack_bytes(&self) -> usize {
        orbist_trace::skip!("Read-only pack size accessor");
        self.pack.len()
    }

    #[must_use]
    pub fn chunk(&self, index: u32) -> Option<HandoffChunk> {
        orbist_trace::skip!("Read-only chunk slice accessor; chunk bytes are not traced");
        let i = usize::try_from(index).ok()?;
        let sha256 = self.manifest.chunk_sha256.get(i)?.clone();
        let start = i.checked_mul(HANDOFF_CHUNK_BYTES)?;
        let end = start
            .saturating_add(HANDOFF_CHUNK_BYTES)
            .min(self.pack.len());
        Some(HandoffChunk {
            handoff_id: self.manifest.handoff_id.clone(),
            index,
            sha256,
            bytes: self.pack.get(start..end)?.to_vec(),
        })
    }
}

pub struct CaptureRequest<'a> {
    pub source: &'a Path,
    pub destination_haves: &'a [String],
    pub transcript: &'a [String],
    pub policy: &'a SensitivePathPolicy,
}

pub(super) fn invalid(detail: impl Into<String>) -> HandoffError {
    orbist_trace::skip!("Pure error constructor");
    HandoffError::new(HandoffRefusal::InvalidHandoff, detail)
}

pub(super) fn git_answer(git: &GitRunner, cwd: &Path, args: &[&str]) -> Result<bool, HandoffError> {
    orbist_trace::skip!("Git yes or no probe; the handoff caller records the result");
    let out = git.run(
        cwd,
        args,
        &GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )?;
    match out.exit_code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(HandoffError::new(
            HandoffRefusal::Failed,
            format!("git {} failed: {}", args.join(" "), out.stderr.trim()),
        )),
    }
}

pub(super) fn single_line(
    git: &GitRunner,
    cwd: &Path,
    args: &[&str],
) -> Result<String, HandoffError> {
    orbist_trace::skip!("Git single line probe; the handoff caller records the result");
    let out = git.run(cwd, args, &GitOptions::default())?;
    let text = out.stdout_text()?;
    let line = text.trim_end_matches(['\n', '\r']);
    if line.is_empty() || line.contains(['\n', '\0']) {
        return Err(invalid(format!(
            "git {} returned an invalid answer.",
            args.join(" ")
        )));
    }
    Ok(line.to_owned())
}

pub(super) fn commit_exists(git: &GitRunner, cwd: &Path, oid: &str) -> Result<bool, HandoffError> {
    orbist_trace::skip!("Git commit existence probe; the handoff caller records the result");
    git_answer(
        git,
        cwd,
        &["rev-parse", "-q", "--verify", &format!("{oid}^{{commit}}")],
    )
}

pub fn repository_haves(repository: &Path) -> Result<Vec<String>, HandoffError> {
    orbist_trace::skip!("Read-only listing of repository commits the destination may have");
    let hardened = harden(repository, &[])?;
    let run = &hardened.run;
    let git_dir = run.run(
        repository,
        &["rev-parse", "--git-dir"],
        &GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )?;
    if !git_dir.success() {
        return Err(HandoffError::new(
            HandoffRefusal::UnsupportedWorkspace,
            "Only Git repositories are supported for handoff transfers.",
        ));
    }
    let mut haves = Vec::new();
    let head = run.run(
        repository,
        &["rev-parse", "-q", "--verify", "HEAD^{commit}"],
        &GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )?;
    if head.success() {
        let oid = head.stdout_text()?.trim().to_owned();
        if !oid.is_empty() {
            haves.push(oid);
        }
    }
    let refs = run.run(
        repository,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(objectname)",
            "refs/heads",
            "refs/remotes",
        ],
        &GitOptions::default(),
    )?;
    for line in refs.stdout_text()?.lines() {
        let oid = line.trim();
        if !oid.is_empty()
            && !haves.iter().any(|h| h == oid)
            && commit_exists(run, repository, oid)?
        {
            haves.push(oid.to_owned());
            if haves.len() == MAX_DESTINATION_HAVES {
                break;
            }
        }
    }
    if haves.is_empty() {
        return Err(HandoffError::new(
            HandoffRefusal::NoCommonAncestor,
            "The destination repository has no commits yet.",
        ));
    }
    Ok(haves)
}

pub fn capture_pack(request: &CaptureRequest<'_>) -> Result<PackOffer, HandoffError> {
    orbist_trace::event!("handoff.pack_capture", "haves": request.destination_haves.len());
    let haves = request.destination_haves;
    if haves.is_empty() || haves.len() > MAX_DESTINATION_HAVES {
        return Err(invalid(format!(
            "Name between 1 and {MAX_DESTINATION_HAVES} commits the destination has."
        )));
    }
    let source = request.source;
    let hardened = harden(source, &[])?;
    let inside = hardened.run.run(
        source,
        &["rev-parse", "--is-inside-work-tree"],
        &GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )?;
    if !inside.success() || inside.stdout_text()?.trim() != "true" {
        return Err(HandoffError::new(
            HandoffRefusal::UnsupportedWorkspace,
            "Only Git worktrees are supported for handoff transfers.",
        ));
    }
    let object_format = single_line(
        &hardened.run,
        source,
        &["rev-parse", "--show-object-format"],
    )?;
    let oid_len = if object_format == "sha256" { 64 } else { 40 };
    if !haves.iter().all(|h| hex_valid(h, oid_len)) {
        return Err(invalid("A destination commit id is malformed."));
    }
    validate::refuse_filtered_paths(&hardened, source)?;
    let mut snapshot = capture::capture_snapshot(&hardened.run, source)?;
    let packed = pack_snapshot(
        &hardened,
        source,
        &snapshot.base_commit,
        snapshot.staged_commit.as_deref(),
        &snapshot.snapshot_commit,
        &object_format,
        request,
    );
    let cleaned = snapshot.cleanup();
    let offer = packed?;
    cleaned?;
    Ok(offer)
}

fn pack_snapshot(
    hardened: &Hardened,
    source: &Path,
    tip: &str,
    staged: Option<&str>,
    snapshot: &str,
    object_format: &str,
    request: &CaptureRequest<'_>,
) -> Result<PackOffer, HandoffError> {
    orbist_trace::skip!("Builds the pack from validated ranges; capture_pack records the offer");
    let prerequisites = common_ancestors(&hardened.run, source, tip, request.destination_haves)?;
    let links = validate::check_range(
        &hardened.validate,
        source,
        snapshot,
        &prerequisites,
        request.policy,
    )?;
    let mut trees = vec![tip, snapshot];
    if let Some(staged_oid) = staged {
        trees.push(staged_oid);
    }
    validate::check_symlinks(&hardened.validate, source, &trees, &links)?;
    let mut revs = format!("{snapshot}\n");
    for prerequisite in &prerequisites {
        revs.push('^');
        revs.push_str(prerequisite);
        revs.push('\n');
    }
    let out = hardened.run.run(
        source,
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
            max_stdout: Some(MAX_HANDOFF_PACK_BYTES),
            ..Default::default()
        },
    )?;
    if out.stdout_truncated {
        return Err(HandoffError::new(
            HandoffRefusal::PackTooLarge,
            format!(
                "The changes pack to more than {MAX_HANDOFF_PACK_BYTES} bytes; push them or carry less."
            ),
        ));
    }
    let pack = out.stdout_bytes;
    let branch = hardened.run.run(
        source,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        &GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )?;
    let source_branch = branch
        .success()
        .then(|| branch.stdout_text().ok().map(|s| s.trim().to_owned()))
        .flatten()
        .filter(|b| !b.is_empty() && b.len() <= 255 && !b.chars().any(char::is_control));
    let chunk_bytes =
        u32::try_from(HANDOFF_CHUNK_BYTES).map_err(|_| invalid("Chunk size exceeds u32."))?;
    let manifest = HandoffManifest {
        version: MANIFEST_VERSION,
        handoff_id: generate_handoff_id()?,
        object_format: object_format.to_owned(),
        prerequisites,
        tip: tip.to_owned(),
        staged: staged.map(str::to_owned),
        snapshot: snapshot.to_owned(),
        source_branch,
        pack_bytes: pack.len() as u64,
        pack_sha256: sha256_hex(&pack),
        chunk_bytes,
        chunk_sha256: pack.chunks(HANDOFF_CHUNK_BYTES).map(sha256_hex).collect(),
        transcript: TranscriptSlice::tail(request.transcript),
    };
    manifest.validate()?;
    Ok(PackOffer {
        manifest,
        pack,
        paths: links.paths.into_iter().collect(),
    })
}

fn common_ancestors(
    git: &GitRunner,
    cwd: &Path,
    tip: &str,
    haves: &[String],
) -> Result<Vec<String>, HandoffError> {
    orbist_trace::skip!("Git ancestor discovery; capture_pack records the offer");
    let mut found = Vec::new();
    for have in haves {
        if !commit_exists(git, cwd, have)? {
            continue;
        }
        let out = git.run(
            cwd,
            &["merge-base", "--all", tip, have],
            &GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )?;
        match out.exit_code {
            Some(0) => found.extend(out.stdout_text()?.lines().map(str::to_owned)),
            Some(1) => {}
            _ => {
                return Err(invalid(format!(
                    "git merge-base failed: {}",
                    out.stderr.trim()
                )));
            }
        }
    }
    found.sort();
    found.dedup();
    if found.is_empty() {
        return Err(HandoffError::new(
            HandoffRefusal::NoCommonAncestor,
            "The destination has none of this checkout's history; fetch the project first.",
        ));
    }
    if found.len() > MAX_PREREQUISITES {
        return Err(invalid(
            "The histories share too many unrelated common ancestors.",
        ));
    }
    Ok(found)
}
