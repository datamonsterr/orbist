use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use orbist_fleet::checkpoint::handoff::{
    CaptureRequest, DiskStaging, HANDOFF_CHUNK_BYTES, HANDOFF_STAGING_TTL, HandoffRefusal,
    ImportRequest, PackOffer, RestoreTarget, SensitivePathPolicy, VerifiedPack, capture_pack,
    import_pack, repository_haves, restore_pack, sweep_expired, verify_checkout,
};

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

static NEXT_DIR: AtomicU32 = AtomicU32::new(0);

fn scratch(name: &str) -> TestResult<PathBuf> {
    let leases = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("checkout-leases-{}", std::process::id()));
    orbist_fleet::checkpoint::checkout::configure(leases);
    let unique = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "orbist-fleet-handoff-{name}-{}-{unique}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&dir));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn t0() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_900_000_000)
}

fn run_git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = Command::new("git")
        .args(["-c", "user.name=test", "-c", "user.email=t@example.invalid"])
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(String::from_utf8(out.stdout)?.trim_end().to_owned())
}

fn write_file(path: &Path, bytes: &[u8]) -> TestResult {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, bytes)?;
    Ok(())
}

fn noise(len: usize, mut seed: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        out.extend_from_slice(&seed.to_le_bytes());
    }
    out.truncate(len);
    out
}

#[cfg(unix)]
fn make_executable(path: &Path) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

struct RepoFixture {
    root: PathBuf,
    src: PathBuf,
    dst: PathBuf,
    staging: PathBuf,
    receipts: PathBuf,
    markers: PathBuf,
}

impl RepoFixture {
    fn new(label: &str) -> TestResult<Self> {
        let real = fs::canonicalize(scratch(label)?)?;
        let root = real
            .to_str()
            .and_then(|path| path.strip_prefix(r"\\?\"))
            .map_or_else(|| real.clone(), PathBuf::from);
        let src = root.join("src");
        let dst = root.join("dst");
        let staging = root.join("staging");
        let receipts = root.join("receipts");
        let markers = root.join("markers");
        fs::create_dir_all(&src)?;
        fs::create_dir_all(&markers)?;
        run_git(&src, &["init", "-q", "-b", "main"])?;
        write_file(&src.join("tracked.txt"), b"base\n")?;
        write_file(&src.join("deleted.txt"), b"remove unstaged\n")?;
        write_file(&src.join("staged_del.txt"), b"remove staged\n")?;
        write_file(&src.join(".gitignore"), b"*.log\n")?;
        run_git(&src, &["add", "."])?;
        run_git(&src, &["commit", "-qm", "base"])?;
        run_git(
            &root,
            &[
                "clone",
                "-q",
                "--no-local",
                src.to_str().ok_or("non-utf8 src")?,
                dst.to_str().ok_or("non-utf8 dst")?,
            ],
        )?;
        Ok(Self {
            root,
            src,
            dst,
            staging,
            receipts,
            markers,
        })
    }

    fn haves(&self) -> TestResult<Vec<String>> {
        Ok(repository_haves(&self.dst)?)
    }

    fn transfer(&self, offer: &PackOffer) -> TestResult<VerifiedPack> {
        let mut stage = DiskStaging::open(&self.staging, offer.manifest().clone(), t0())?;
        for idx in 0..u32::try_from(offer.chunk_count())? {
            let chunk = offer.chunk(idx).ok_or("missing offer chunk")?;
            stage.accept(&chunk, t0())?;
        }
        Ok(stage.finish(t0())?)
    }

    fn fresh_target(&self, name: &str) -> RestoreTarget {
        RestoreTarget::FreshWorktree {
            repository: self.dst.clone(),
            path: self.root.join(name),
            branch: format!("handoff/{name}"),
        }
    }
}

#[cfg(unix)]
fn arm_hooks(repo: &Path, markers: &Path, tag: &str) -> TestResult {
    let hooks_dir = repo.join(".git/hooks");
    fs::create_dir_all(&hooks_dir)?;
    for hook in ["post-checkout", "pre-commit", "post-commit", "post-merge"] {
        let script = hooks_dir.join(hook);
        let marker = markers.join(format!("{tag}-{hook}"));
        write_file(
            &script,
            format!("#!/bin/sh\necho fired > '{}'\nexit 0\n", marker.display()).as_bytes(),
        )?;
        make_executable(&script)?;
    }
    Ok(())
}

fn fired_markers(markers: &Path) -> TestResult<BTreeSet<String>> {
    let mut set = BTreeSet::new();
    for entry in fs::read_dir(markers)? {
        let entry = entry?;
        if let Some(name) = entry.file_name().to_str() {
            set.insert(name.to_owned());
        }
    }
    Ok(set)
}

fn quarantine_count(repo: &Path) -> TestResult<usize> {
    let objects = repo.join(".git/objects");
    let mut count = 0;
    for entry in fs::read_dir(objects)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with("incoming-handoff-"))
        {
            count += 1;
        }
    }
    Ok(count)
}

#[test]
fn preserves_unpushed_staged_split_unstaged_untracked_and_blocks_hooks() -> TestResult {
    let fx = RepoFixture::new("pack-full")?;
    write_file(&fx.src.join("ahead.txt"), b"unpushed commit\n")?;
    run_git(&fx.src, &["add", "ahead.txt"])?;
    run_git(&fx.src, &["commit", "-qm", "unpushed one"])?;

    #[cfg(unix)]
    {
        arm_hooks(&fx.src, &fx.markers, "src")?;
        arm_hooks(&fx.dst, &fx.markers, "dst")?;
    }

    write_file(&fx.src.join("tracked.txt"), b"staged version\n")?;
    run_git(&fx.src, &["add", "tracked.txt"])?;
    write_file(&fx.src.join("tracked.txt"), b"unstaged version\n")?;

    write_file(&fx.src.join("staged_new.txt"), b"staged add\n")?;
    run_git(&fx.src, &["add", "staged_new.txt"])?;
    write_file(&fx.src.join("staged_new.txt"), b"staged add edited\n")?;

    run_git(&fx.src, &["rm", "-q", "staged_del.txt"])?;
    fs::remove_file(fx.src.join("deleted.txt"))?;
    write_file(&fx.src.join("notes/untracked.txt"), b"untracked note\n")?;
    write_file(&fx.src.join("build.log"), b"ignored stays behind\n")?;

    #[cfg(unix)]
    {
        write_file(&fx.src.join("run.sh"), b"#!/bin/sh\necho ok\n")?;
        make_executable(&fx.src.join("run.sh"))?;
        std::os::unix::fs::symlink("tracked.txt", fx.src.join("safe_link"))?;
    }

    let policy = SensitivePathPolicy::default();
    let haves = fx.haves()?;
    let transcript = vec!["turn 1 ok".to_owned(), "turn 2 ready".to_owned()];
    let offer = capture_pack(&CaptureRequest {
        source: &fx.src,
        destination_haves: &haves,
        transcript: &transcript,
        policy: &policy,
    })?;
    assert!(offer.manifest().staged.is_some());
    assert_eq!(offer.manifest().transcript.lines, transcript);

    let refs = run_git(&fx.src, &["for-each-ref", "refs/orbist/"])?;
    assert!(refs.is_empty(), "leftover source refs: {refs}");

    let verified = fx.transfer(&offer)?;
    let target = fx.fresh_target("wt1");
    let receipt = restore_pack(&verified, &target, &policy)?;
    assert_eq!(receipt.tip, offer.manifest().tip);
    assert_eq!(receipt.staged, offer.manifest().staged);
    assert_eq!(quarantine_count(&fx.dst)?, 0);
    assert!(fired_markers(&fx.markers)?.is_empty());

    let wt = &receipt.worktree;
    verify_checkout(wt, offer.manifest())?;
    write_file(&wt.join("unreviewed"), b"later edit")?;
    assert!(verify_checkout(wt, offer.manifest()).is_err());
    fs::remove_file(wt.join("unreviewed"))?;
    assert_eq!(
        fs::read_to_string(wt.join("ahead.txt"))?,
        "unpushed commit\n"
    );
    assert_eq!(run_git(wt, &["show", ":tracked.txt"])?, "staged version");
    assert_eq!(
        fs::read_to_string(wt.join("tracked.txt"))?,
        "unstaged version\n"
    );
    assert_eq!(run_git(wt, &["show", ":staged_new.txt"])?, "staged add");
    assert_eq!(
        fs::read_to_string(wt.join("staged_new.txt"))?,
        "staged add edited\n"
    );
    assert!(!wt.join("staged_del.txt").exists());
    assert!(run_git(wt, &["cat-file", "-e", ":staged_del.txt"]).is_err());
    assert!(!wt.join("deleted.txt").exists());
    assert_eq!(
        fs::read_to_string(wt.join("notes/untracked.txt"))?,
        "untracked note\n"
    );
    assert!(!wt.join("build.log").exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_ne!(
            fs::metadata(wt.join("run.sh"))?.permissions().mode() & 0o111,
            0
        );
        assert_eq!(
            fs::read_link(wt.join("safe_link"))?,
            PathBuf::from("tracked.txt")
        );
    }
    Ok(())
}

#[test]
fn resumable_chunks_reject_corruption_and_recover_after_restart() -> TestResult {
    let fx = RepoFixture::new("pack-resume")?;
    write_file(
        &fx.src.join("big.bin"),
        &noise(HANDOFF_CHUNK_BYTES + 4096, 17),
    )?;
    let policy = SensitivePathPolicy::default();
    let haves = fx.haves()?;
    let offer = capture_pack(&CaptureRequest {
        source: &fx.src,
        destination_haves: &haves,
        transcript: &[],
        policy: &policy,
    })?;
    assert!(offer.chunk_count() >= 2);

    let c0 = offer.chunk(0).ok_or("missing c0")?;
    let c1 = offer.chunk(1).ok_or("missing c1")?;
    let mut stage = DiskStaging::open(&fx.staging, offer.manifest().clone(), t0())?;
    stage.accept(&c0, t0())?;

    let mut corrupt = c1.clone();
    corrupt.bytes[0] ^= 0xff;
    let err = stage
        .accept(&corrupt, t0())
        .err()
        .ok_or("expected checksum mismatch")?;
    assert_eq!(err.refusal, HandoffRefusal::ChecksumMismatch);
    assert_eq!(stage.missing(), vec![1]);
    drop(stage);

    let later = t0() + Duration::from_secs(30);
    let mut reopened = DiskStaging::open(&fx.staging, offer.manifest().clone(), later)?;
    assert_eq!(reopened.missing(), vec![1]);
    reopened.accept(&c1, later)?;

    let c0_path = fx
        .staging
        .join(&offer.manifest().handoff_id)
        .join("chunk-00000");
    let mut on_disk = fs::read(&c0_path)?;
    on_disk[12] ^= 1;
    fs::write(&c0_path, on_disk)?;

    let finish_err = reopened
        .finish(later)
        .err()
        .ok_or("expected on-disk corruption error")?;
    assert_eq!(finish_err.refusal, HandoffRefusal::ChecksumMismatch);

    let mut resumed = DiskStaging::open(&fx.staging, offer.manifest().clone(), later)?;
    assert_eq!(resumed.missing(), vec![0]);
    resumed.accept(&c0, later)?;
    let verified = resumed.finish(later)?;
    assert!(!fx.staging.join(&offer.manifest().handoff_id).exists());

    let receipt = restore_pack(&verified, &fx.fresh_target("resumed"), &policy)?;
    assert_eq!(
        fs::read(receipt.worktree.join("big.bin"))?,
        fs::read(fx.src.join("big.bin"))?
    );

    let mut expiring = DiskStaging::open(&fx.staging, offer.manifest().clone(), t0())?;
    let past_ttl = t0() + HANDOFF_STAGING_TTL + Duration::from_secs(5);
    let exp_err = expiring
        .accept(&c0, past_ttl)
        .err()
        .ok_or("expected staging expired")?;
    assert_eq!(exp_err.refusal, HandoffRefusal::StagingExpired);
    assert_eq!(sweep_expired(&fx.staging, past_ttl)?, 0);
    Ok(())
}

#[test]
fn receipt_deduplicates_import_across_restart_and_blocks_key_conflict() -> TestResult {
    let fx = RepoFixture::new("pack-dedup")?;
    write_file(&fx.src.join("tracked.txt"), b"staged\n")?;
    run_git(&fx.src, &["add", "tracked.txt"])?;
    write_file(&fx.src.join("tracked.txt"), b"unstaged\n")?;

    let policy = SensitivePathPolicy::default();
    let haves = fx.haves()?;
    let offer = capture_pack(&CaptureRequest {
        source: &fx.src,
        destination_haves: &haves,
        transcript: &[],
        policy: &policy,
    })?;
    let verified = fx.transfer(&offer)?;
    let target = fx.fresh_target("dedup-wt");

    let first = import_pack(
        &verified,
        &ImportRequest {
            key: "move-task-99",
            receipt_dir: &fx.receipts,
            target: target.clone(),
            policy: &policy,
        },
    )?;
    assert!(!first.deduplicated);

    let retry = import_pack(
        &verified,
        &ImportRequest {
            key: "move-task-99",
            receipt_dir: &fx.receipts,
            target: target.clone(),
            policy: &policy,
        },
    )?;
    assert!(retry.deduplicated);
    assert_eq!(retry.receipt, first.receipt);

    let conflict_target = fx.fresh_target("other-wt");
    let conflict = import_pack(
        &verified,
        &ImportRequest {
            key: "move-task-99",
            receipt_dir: &fx.receipts,
            target: conflict_target,
            policy: &policy,
        },
    )
    .err()
    .ok_or("expected key conflict")?;
    assert_eq!(conflict.refusal, HandoffRefusal::KeyConflict);
    Ok(())
}

fn expect_capture_refusal(
    source: &Path,
    haves: &[String],
    policy: &SensitivePathPolicy,
    expected: HandoffRefusal,
    label: &str,
) -> TestResult {
    let refusal = capture_pack(&CaptureRequest {
        source,
        destination_haves: haves,
        transcript: &[],
        policy,
    })
    .err()
    .ok_or(label)?
    .refusal;
    assert_eq!(refusal, expected);
    Ok(())
}

#[test]
fn refuses_sensitive_paths_filters_symlinks_and_non_git_workspaces() -> TestResult {
    let fx = RepoFixture::new("pack-refuse")?;
    let policy = SensitivePathPolicy::default();
    let haves = fx.haves()?;

    let non_git = fx.root.join("plain-folder");
    fs::create_dir_all(&non_git)?;
    write_file(&non_git.join("file.txt"), b"plain")?;
    assert_eq!(
        repository_haves(&non_git)
            .err()
            .ok_or("expected non-git refusal")?
            .refusal,
        HandoffRefusal::UnsupportedWorkspace
    );
    expect_capture_refusal(
        &non_git,
        &haves,
        &policy,
        HandoffRefusal::UnsupportedWorkspace,
        "expected non-git capture refusal",
    )?;

    write_file(&fx.src.join(".env"), b"SECRET=1\n")?;
    expect_capture_refusal(
        &fx.src,
        &haves,
        &policy,
        HandoffRefusal::SensitivePathBlocked,
        "expected sensitive path refusal",
    )?;
    fs::remove_file(fx.src.join(".env"))?;

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("../outside.txt", fx.src.join("escape"))?;
        expect_capture_refusal(
            &fx.src,
            &haves,
            &policy,
            HandoffRefusal::SymlinkEscape,
            "expected symlink escape refusal",
        )?;
        fs::remove_file(fx.src.join("escape"))?;
    }

    write_file(&fx.src.join(".gitattributes"), b"*.sec filter=vault\n")?;
    write_file(&fx.src.join("secret.sec"), b"data\n")?;
    run_git(&fx.src, &["config", "filter.vault.clean", "cat"])?;
    expect_capture_refusal(
        &fx.src,
        &haves,
        &policy,
        HandoffRefusal::FilteredContent,
        "expected filter refusal",
    )?;
    run_git(&fx.src, &["config", "--unset", "filter.vault.clean"])?;
    fs::remove_file(fx.src.join(".gitattributes"))?;
    fs::remove_file(fx.src.join("secret.sec"))?;

    run_git(&fx.src, &["config", "core.sparseCheckout", "true"])?;
    expect_capture_refusal(
        &fx.src,
        &haves,
        &policy,
        HandoffRefusal::UnsupportedWorkspace,
        "expected sparse refusal",
    )?;
    run_git(&fx.src, &["config", "--unset", "core.sparseCheckout"])?;

    let unrelated = fx.root.join("unrelated");
    fs::create_dir_all(&unrelated)?;
    run_git(&unrelated, &["init", "-q", "-b", "main"])?;
    write_file(&unrelated.join("a.txt"), b"other\n")?;
    run_git(&unrelated, &["add", "."])?;
    run_git(&unrelated, &["commit", "-qm", "other"])?;
    let other_haves = repository_haves(&unrelated)?;
    expect_capture_refusal(
        &fx.src,
        &other_haves,
        &policy,
        HandoffRefusal::NoCommonAncestor,
        "expected no common ancestor",
    )?;
    Ok(())
}

#[test]
fn protects_dirty_destination_and_rolls_back_in_place_on_ignored_collision() -> TestResult {
    let fx = RepoFixture::new("pack-rollback")?;
    write_file(&fx.src.join("collide.txt"), b"from source\n")?;
    let policy = SensitivePathPolicy::default();
    let haves = fx.haves()?;
    let offer = capture_pack(&CaptureRequest {
        source: &fx.src,
        destination_haves: &haves,
        transcript: &[],
        policy: &policy,
    })?;
    let verified = fx.transfer(&offer)?;

    write_file(&fx.dst.join("tracked.txt"), b"local dirty edit\n")?;
    let dirty_err = restore_pack(
        &verified,
        &RestoreTarget::InPlace {
            worktree: fx.dst.clone(),
            branch: "handoff/dirty".to_owned(),
        },
        &policy,
    )
    .err()
    .ok_or("expected dirty destination refusal")?;
    assert_eq!(dirty_err.refusal, HandoffRefusal::DestinationDirty);
    assert_eq!(
        fs::read_to_string(fx.dst.join("tracked.txt"))?,
        "local dirty edit\n"
    );

    run_git(&fx.dst, &["checkout", "--", "tracked.txt"])?;
    write_file(&fx.dst.join(".git/info/exclude"), b"collide.txt\n")?;
    write_file(&fx.dst.join("collide.txt"), b"keep ignored local\n")?;

    let collision_err = restore_pack(
        &verified,
        &RestoreTarget::InPlace {
            worktree: fx.dst.clone(),
            branch: "handoff/collide".to_owned(),
        },
        &policy,
    )
    .err()
    .ok_or("expected ignored file collision refusal")?;
    assert_eq!(collision_err.refusal, HandoffRefusal::DestinationDirty);
    assert_eq!(
        fs::read_to_string(fx.dst.join("collide.txt"))?,
        "keep ignored local\n"
    );
    assert_eq!(
        run_git(&fx.dst, &["symbolic-ref", "--short", "HEAD"])?,
        "main"
    );
    assert!(
        run_git(
            &fx.dst,
            &[
                "show-ref",
                "--verify",
                "--quiet",
                "refs/heads/handoff/collide"
            ]
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn export_survives_restart_and_rejects_stale_or_modified_chunks() -> TestResult {
    let fx = RepoFixture::new("export-retry")?;
    write_file(&fx.src.join("notes"), b"unpublished")?;
    run_git(&fx.src, &["add", "notes"])?;
    run_git(&fx.src, &["commit", "-qm", "ahead"])?;
    write_file(&fx.src.join("local"), b"not tracked")?;
    let offer = capture_pack(&CaptureRequest {
        source: &fx.src,
        destination_haves: &fx.haves()?,
        transcript: &[],
        policy: &SensitivePathPolicy::default(),
    })?;
    assert_eq!(offer.changed_paths(), ["local", "notes"]);
    let id = &offer.manifest().handoff_id;
    let mut stage = DiskStaging::open(&fx.staging, offer.manifest().clone(), t0())?;
    let first = offer.chunk(0).ok_or("no first chunk")?;
    stage.accept(&first, t0())?;
    drop(stage);
    assert!(DiskStaging::resume(&fx.staging, "../../etc", t0()).is_err());
    let mut stage = DiskStaging::resume(&fx.staging, id, t0())?;
    assert_eq!(stage.chunk(0, t0())?, first.bytes);
    assert!(stage.chunk(u32::MAX, t0()).is_err());
    assert_eq!(stage.verified(t0())?.bytes(), first.bytes);
    fs::write(
        fx.staging.join(id).join("chunk-00000"),
        vec![0; first.bytes.len()],
    )?;
    assert!(stage.chunk(0, t0()).is_err());
    assert_eq!(stage.missing(), [0]);
    stage.accept(&first, t0())?;
    assert!(
        DiskStaging::resume(
            &fx.staging,
            id,
            t0() + HANDOFF_STAGING_TTL + Duration::from_secs(1)
        )
        .is_err()
    );
    assert!(!fx.staging.join(id).exists());
    Ok(())
}

#[test]
fn checkpoint_switch_checks_canonical_checkout_and_allows_linked_worktree() -> TestResult {
    use orbist_fleet::checkpoint::{
        checkout::{Alternative, Reservation},
        handoff::{RestoreError, restore_pack_except},
    };
    let fx = RepoFixture::new("busy-switch")?;
    let policy = SensitivePathPolicy::default();
    let offer = capture_pack(&CaptureRequest {
        source: &fx.src,
        destination_haves: &fx.haves()?,
        transcript: &[],
        policy: &policy,
    })?;
    let pack = fx.transfer(&offer)?;
    let target = RestoreTarget::InPlace {
        worktree: fx.dst.clone(),
        branch: "handoff/busy".into(),
    };
    fs::create_dir(fx.dst.join("nested"))?;
    #[cfg(unix)]
    let alias = {
        let path = fx.root.join("alias");
        std::os::unix::fs::symlink(&fx.dst, &path)?;
        path
    };
    #[cfg(not(unix))]
    let alias = fx.dst.clone();
    let missing = fx.root.join("creating");
    let nested = Reservation::turn(&missing.join("submodule"), "nested")?;
    let blocked = restore_pack(&pack, &fx.fresh_target("creating"), &policy)
        .err()
        .ok_or("expected busy fresh worktree")?;
    assert_eq!(blocked.refusal, HandoffRefusal::WorkspaceBusy);
    assert!(blocked.detail.contains("nested"));
    assert_eq!(blocked.busy, ["nested"]);
    assert!(!missing.exists());
    drop(nested);
    let turn = Reservation::turn(&alias.join("nested/../nested"), "task-42")?;
    let refusal = restore_pack(&pack, &target, &policy)
        .err()
        .ok_or("expected busy")?;
    assert_eq!(refusal.refusal, HandoffRefusal::WorkspaceBusy);
    assert!(refusal.detail.contains("task-42"));
    assert_eq!(refusal.busy, ["task-42"]);
    assert!(
        refusal
            .detail
            .contains("rewind the conversation without restoring files")
    );
    assert_eq!(run_git(&fx.dst, &["branch", "--show-current"])?, "main");
    let Err(RestoreError::Busy(busy)) = restore_pack_except(&pack, &target, &policy, Some("other"))
    else {
        return Err("missing structured refusal".into());
    };
    assert_eq!(busy.runs, ["task-42"]);
    assert_eq!(busy.alternative, Alternative::RewindConversationOnly);
    run_git(
        &fx.dst,
        &["worktree", "add", "--detach", "../other", "HEAD"],
    )?;
    let _other = Reservation::turn(&fx.dst.join("../other"), "task-43")?;
    restore_pack_except(&pack, &target, &policy, Some("task-42"))?;
    drop(turn);
    assert_eq!(
        run_git(&fx.dst, &["branch", "--show-current"])?,
        "handoff/busy"
    );
    Ok(())
}

#[test]
fn divergent_linked_worktrees_keep_their_branches_and_edits() -> TestResult {
    let fx = RepoFixture::new("divergent")?;
    let src = fx.root.join("left");
    let dst = fx.root.join("right");
    for (repo, name) in [(&fx.src, "left"), (&fx.dst, "right")] {
        run_git(
            repo,
            &["worktree", "add", "-b", "topic", &format!("../{name}")],
        )?;
        let linked = fx.root.join(name);
        fs::write(linked.join("tracked.txt"), name)?;
        run_git(&linked, &["commit", "-am", name])?;
        fs::write(linked.join("tracked.txt"), format!("dirty {name}"))?;
    }
    let tip = |repo: &Path| run_git(repo, &["rev-parse", "HEAD"]);
    let before = tip(&dst)?;
    assert_ne!(tip(&src)?, before);
    let policy = SensitivePathPolicy::default();
    let offer = capture_pack(&CaptureRequest {
        source: &src,
        destination_haves: &fx.haves()?,
        transcript: &[],
        policy: &policy,
    })?;
    assert_eq!(offer.manifest().source_branch.as_deref(), Some("topic"));
    let verified = fx.transfer(&offer)?;
    let conflict = RestoreTarget::FreshWorktree {
        repository: fx.dst.clone(),
        path: fx.root.join("conflict"),
        branch: "topic".into(),
    };
    let error = restore_pack(&verified, &conflict, &policy)
        .err()
        .ok_or("reused branch")?;
    assert!(error.detail.contains("already exists"));
    assert!(!fx.root.join("conflict").exists());
    let restored = restore_pack(&verified, &fx.fresh_target("new"), &policy)?;
    assert_eq!(tip(&restored.worktree)?, tip(&src)?);
    assert_eq!(
        fs::read(restored.worktree.join("tracked.txt"))?,
        b"dirty left"
    );
    assert_eq!(tip(&dst)?, before);
    assert_eq!(run_git(&fx.dst, &["rev-parse", "topic"])?, before);
    assert_eq!(fs::read(dst.join("tracked.txt"))?, b"dirty right");
    Ok(())
}

#[test]
fn negotiated_pack_skips_shared_blob_and_sweep_preserves_live_copy() -> TestResult {
    let fx = RepoFixture::new("missing")?;
    let base = fx.haves()?;
    fs::write(fx.src.join("shared"), noise(HANDOFF_CHUNK_BYTES, 23))?;
    run_git(&fx.src, &["add", "shared"])?;
    run_git(&fx.src, &["commit", "-qm", "shared"])?;
    run_git(&fx.dst, &["fetch", "origin"])?;
    fs::write(fx.src.join("new"), "missing")?;
    let policy = SensitivePathPolicy::default();
    let capture = |haves: &[String]| {
        capture_pack(&CaptureRequest {
            source: &fx.src,
            destination_haves: haves,
            transcript: &[],
            policy: &policy,
        })
    };
    let full = capture(&base)?;
    let small = capture(&fx.haves()?)?;
    assert!(full.pack_bytes() > HANDOFF_CHUNK_BYTES);
    assert!(small.pack_bytes() < 4096);
    let mut abandoned = DiskStaging::open(&fx.staging, full.manifest().clone(), t0())?;
    abandoned.accept(&full.chunk(0).ok_or("first")?, t0())?;
    drop(abandoned);
    let now = t0() + HANDOFF_STAGING_TTL - Duration::from_secs(1);
    let mut live = DiskStaging::open(&fx.staging, small.manifest().clone(), now)?;
    live.accept(&small.chunk(0).ok_or("delta")?, now)?;
    drop(live);
    let now = now + Duration::from_secs(2);
    assert_eq!(sweep_expired(&fx.staging, now)?, 1);
    assert!(!fx.staging.join(&full.manifest().handoff_id).exists());
    let pack = DiskStaging::resume(&fx.staging, &small.manifest().handoff_id, now)?.finish(now)?;
    let restored = restore_pack(&pack, &fx.fresh_target("delta"), &policy)?;
    assert_eq!(
        fs::read(restored.worktree.join("shared"))?,
        fs::read(fx.src.join("shared"))?
    );
    assert_eq!(fs::read(restored.worktree.join("new"))?, b"missing");
    Ok(())
}
