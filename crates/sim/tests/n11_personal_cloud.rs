#[path = "support/setup.rs"]
mod setup;
use orbist_engine::{inventory::*, setup::*};
use orbist_store::Store;
use setup::*;
use std::{fs, path::Path};

fn file(path: &str, bytes: &[u8]) -> SetupStep {
    SetupStep::WriteFile {
        id: path.into(),
        relative_path: path.into(),
        content: bytes.to_vec(),
        executable: false,
        kind: ManagedKind::AmbiguousDotfile,
    }
}

fn login() -> SetupStep {
    SetupStep::TrustBoundary {
        id: "signin".into(),
        target: "worker".into(),
    }
}

fn verify(session: &mut SetupSession, paths: &[&str], passing: bool) -> bool {
    let mut verifier = FsReadinessVerifier {
        versions: [("fmt".into(), "2".into())].into(),
        project_check: if passing {
            Ok(())
        } else {
            Err("failed".into())
        },
    };
    session
        .verify_readiness(
            &mut verifier,
            &ReadinessSpec {
                required_paths: paths.iter().map(Into::into).collect(),
                expected_versions: vec![VersionExpectation {
                    name: "fmt".into(),
                    expected_version: "2".into(),
                }],
                permission_checks: vec![PermissionExpectation {
                    relative_path: ".orbist/tools/fmt-2".into(),
                    require_executable: true,
                }],
                project_check_name: "build".into(),
            },
        )
        .ready
}

#[test]
fn setup_session() -> anyhow::Result<()> {
    use orbist_fleet::Coordinator;
    use orbist_headless::access::Invite;
    use orbist_protocol::{NodeKey, PeerIdentity, Role, TailnetId, Timestamp};
    let peer = |name: &str| PeerIdentity {
        node_key: NodeKey(name.into()),
        device_name: name.into(),
        tailnet_id: TailnetId("work".into()),
    };
    let owner = tempfile::tempdir()?;
    let worker = tempfile::tempdir()?;
    let mut home = Coordinator::restore(
        peer("home"),
        ([127, 0, 0, 1], 0).into(),
        Store::open(&owner.path().join("home"))?,
    )?;
    let target = peer("new");
    let invite = || Invite::new(&home, target.clone(), Role::Worker, Timestamp(10));
    let first = invite()?;
    let second = invite()?;
    let phrase = first.phrase();
    let offer = first.confirm(
        &mut home,
        &target,
        Role::Worker,
        &phrase,
        true,
        Timestamp(1),
    )?;
    assert!(
        second
            .confirm(
                &mut home,
                &target,
                Role::Worker,
                &phrase,
                true,
                Timestamp(2)
            )
            .is_err()
    );
    assert_eq!(offer.role, Role::Worker);
    let path = owner.path().join("first-mate");
    let mut db = Store::open(&path)?;
    let mut session = SetupSession::new(
        "environment-new",
        TargetOs::Linux,
        worker.path(),
        vec![file("skills/rust", b"review"), tool(), login()],
    );
    let mut grants = SetupGrants::local_only();
    let mut host = Packages::default();
    let progress = session.apply_all(&grants, &mut host)?;
    assert_eq!((progress.completed, progress.held), (2, 1));
    assert!(!verify(&mut session, &["skills/rust"], true));
    session.save_to_journal(&mut db)?;
    drop(db);
    let mut db = Store::open(&path)?;
    let mut restored = SetupSession::load_from_journal(&db, "environment-new")?
        .ok_or_else(|| anyhow::anyhow!("missing session"))?;
    assert_eq!(restored, session);
    assert_eq!(fs::read(worker.path().join("skills/rust"))?, b"review");
    grants.grant_consent("signin", ConsentKind::NewTrust);
    restored.resume(&grants, &mut host)?;
    assert!(verify(&mut restored, &["skills/rust"], true));
    restored.save_to_journal(&mut db)?;
    assert_eq!(
        SetupSession::load_from_journal(&db, &restored.id)?.map(|s| s.state),
        Some(SessionState::Ready)
    );
    Ok(())
}

#[test]
fn correct_memory() -> anyhow::Result<()> {
    let device = DeviceId::new("worker")?;
    let mut scanner = MachineScanner::new(device.clone(), VaultCatalog::default());
    scanner.set_consent(ScanConsent::new(
        ConsentId::new("read")?,
        device.clone(),
        ScanMode::Once,
        Scope::ALL.into(),
    ));
    let mut adapter = SimulatedAdapter::new(
        Platform::Linux,
        [("EDITOR".into(), "vi".into())].into(),
        [(".gitconfig".into(), "[init]\ndefaultBranch = main\n".into())].into(),
        vec![RawPackage {
            manager: "apt".into(),
            name: "git".into(),
            version: "2".into(),
        }],
        RawResources {
            os: "linux".into(),
            arch: "x86_64".into(),
            cpu_cores: 4,
            memory_mb: 8192,
            disk_free_mb: 9000,
        },
    );
    let delta = scanner.scan_once(&mut adapter)?;
    let mut owner = InventoryMemory::new(device.clone());
    let mut peer = InventoryMemory::new(device);
    for node in [&mut owner, &mut peer] {
        node.apply_delta(&delta)?;
        node.record_commit();
    }
    let editor = ItemId::new(Scope::Variables, "EDITOR");
    let stale = peer.inspect().items.into_values().collect::<Vec<_>>();
    for scope in Scope::ALL {
        assert!(stale.iter().any(|item| item.id.scope == scope));
    }
    let corrected = SanitizedValue::Text("hx".into());
    owner.apply_change(InventoryChange::Correct(editor.clone(), corrected.clone()))?;
    for item in &stale {
        if item.id != editor {
            owner.apply_change(InventoryChange::Forget(item.id.clone()))?;
        }
    }
    owner.merge_remote(&stale, &[]);
    let view = owner.inspect();
    assert_eq!(view.items.len(), 1);
    assert!(view.retention.retained_commits > 0 && !view.retention.explanation.is_empty());
    peer.merge_remote(
        &view.items.into_values().collect::<Vec<_>>(),
        &view.tombstones.into_values().collect::<Vec<_>>(),
    );
    peer.apply_delta(&delta)?;
    let final_view = peer.inspect();
    assert_eq!(final_view.items[&editor].value, corrected);
    assert_eq!(final_view.tombstones.len(), stale.len() - 1);
    assert_eq!(final_view.items.len(), 1);
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = std::process::Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Orbist",
            "-c",
            "user.email=orbist@example.invalid",
        ])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

#[test]
fn native_bootstrap() -> anyhow::Result<()> {
    let source = tempfile::tempdir()?;
    let target = tempfile::tempdir()?;
    let repo = source.path().join("repo");
    let feature = source.path().join("worktrees/feature");
    fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-q"])?;
    fs::write(repo.join("README"), "orbist")?;
    fs::create_dir(repo.join("src"))?;
    fs::write(repo.join("src/lib.txt"), "main")?;
    git(&repo, &["add", "."])?;
    git(&repo, &["commit", "-qm", "main"])?;
    fs::create_dir_all(feature.parent().unwrap_or(Path::new(".")))?;
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            feature.to_str().unwrap_or_default(),
        ],
    )?;
    fs::write(feature.join("feature.txt"), "feature")?;
    git(&feature, &["add", "."])?;
    git(&feature, &["commit", "-qm", "feature"])?;
    fs::write(feature.join("edit"), "checkpoint")?;

    let worktrees = git(&repo, &["worktree", "list", "--porcelain"])?;
    assert_eq!(worktrees.matches("worktree ").count(), 2);
    assert!(worktrees.contains("branch refs/heads/feature"));
    let main_head = git(&repo, &["rev-parse", "HEAD"])?;
    let feature_head = git(&feature, &["rev-parse", "HEAD"])?;
    assert_ne!(main_head, feature_head);
    fs::write(repo.join("HEAD-id"), &main_head)?;
    fs::write(feature.join("HEAD-id"), &feature_head)?;

    let mut paths = Vec::new();
    for (root, prefix) in [(&repo, "repo"), (&feature, "worktrees/feature")] {
        let tracked = git(root, &["ls-files"])?;
        for name in tracked.lines().chain(["HEAD-id"]) {
            paths.push(format!("{prefix}/{name}"));
        }
    }
    paths.push("worktrees/feature/edit".into());
    let mut steps = vec![tool()];
    for path in &paths {
        steps.push(file(path, &fs::read(source.path().join(path))?));
    }
    let mut session = SetupSession::new("native", TargetOs::Linux, target.path(), steps);
    let mut host = Packages::default();
    session.apply_all(&SetupGrants::local_only(), &mut host)?;
    assert_eq!(host.0, vec![]);
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    assert!(!verify(&mut session, &refs, false));
    assert!(verify(&mut session, &refs, true));
    for path in &paths {
        assert_eq!(
            fs::read(target.path().join(path))?,
            fs::read(source.path().join(path))?
        );
    }
    assert!(paths.contains(&"worktrees/feature/feature.txt".to_owned()));
    assert!(!paths.contains(&"repo/feature.txt".to_owned()));
    assert_eq!(
        fs::read_to_string(target.path().join("worktrees/feature/HEAD-id"))?,
        git(&feature, &["rev-parse", "HEAD"])?
    );
    Ok(())
}

#[test]
fn resume_steps() -> anyhow::Result<()> {
    let coordinator = tempfile::tempdir()?;
    let target = tempfile::tempdir()?;
    let path = coordinator.path().join("session");
    let mut session = SetupSession::new(
        "boot",
        TargetOs::Linux,
        target.path(),
        vec![
            tool(),
            login(),
            system(),
            SetupStep::Destructive {
                id: "delete".into(),
                description: "old workspace".into(),
            },
            file("other/project", b"ready"),
        ],
    );
    session.mark_in_flight("tool", None)?;
    session.save_to_journal(&mut Store::open(&path)?)?;
    let mut grants = SetupGrants::local_only();
    let mut packages = Packages::default();
    session.apply_step("tool", &grants, &mut packages)?;
    drop(session);
    let mut session = SetupSession::load_from_journal(&Store::open(&path)?, "boot")?
        .ok_or_else(|| anyhow::anyhow!("missing session"))?;
    let first = session.resume(&grants, &mut packages)?;
    assert_eq!((first.completed, first.held), (2, 3));
    assert!(
        session.records["tool"]
            .receipt
            .as_ref()
            .is_some_and(|r| r.reconciled)
    );
    assert_eq!(fs::read(target.path().join("other/project"))?, b"ready");
    let record = session.records["tool"].clone();
    grants.grant_consent("signin", ConsentKind::NewTrust);
    assert_eq!(session.resume(&grants, &mut packages)?.held, 2);
    assert_eq!(session.records["tool"], record);
    assert_eq!(packages.0, vec![]);
    Ok(())
}

#[test]
fn repair_drift() -> anyhow::Result<()> {
    let target = tempfile::tempdir()?;
    let mut session = SetupSession::new(
        "managed",
        TargetOs::Linux,
        target.path(),
        vec![tool(), file(".gitconfig", b"original")],
    );
    session.apply_all(&SetupGrants::local_only(), &mut Packages::default())?;
    let mut entries = Vec::new();
    for id in ["tool", ".gitconfig"] {
        let write = &session.records[id].owned_writes[0];
        let path = target.path().join(&write.relative_path);
        entries.push(DriftEntry {
            step_id: id.into(),
            relative_path: write.relative_path.clone(),
            kind: write.kind,
            expected_digest: write.after_digest,
            expected_content: fs::read(&path)?,
            executable: id == "tool",
        });
        fs::write(path, b"local")?;
    }
    let run = |enabled| reconcile_drift(target.path(), &entries, &DriftPolicy { enabled });
    assert!(matches!(
        &run(true)?[..],
        [
            DriftOutcome::Repaired { .. },
            DriftOutcome::NeedsReview { .. }
        ]
    ));
    assert!(matches!(run(true)?[0], DriftOutcome::Unchanged { .. }));
    let tool = target.path().join(&entries[0].relative_path);
    fs::write(&tool, b"again")?;
    assert!(
        run(false)?
            .iter()
            .all(|o| matches!(o, DriftOutcome::Disabled { .. }))
    );
    assert_eq!(fs::read(tool)?, b"again");
    assert_eq!(fs::read(target.path().join(".gitconfig"))?, b"local");
    Ok(())
}
