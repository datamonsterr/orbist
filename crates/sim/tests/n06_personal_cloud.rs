use orbist_domain::recovery::{EffectDecision, EffectOutcome};
use orbist_fleet::{AttemptId, Package, TurnEvidence, backup::*, capture, receive, restore};
use orbist_store::Store;
use std::{fs, path::Path, process::Command};

type Test = Result<(), Box<dyn std::error::Error>>;
fn evidence() -> TurnEvidence {
    TurnEvidence {
        attempt: AttemptId("attempt".into()),
        objective: "fix".into(),
        acceptance: vec!["tests".into()],
        completed: vec!["edit".into()],
        tool_results: vec!["verified".into()],
        provider_session: Some("session".into()),
        artifacts: vec!["log".into()],
    }
}
fn package(dir: &Path, git: bool) -> Result<Package, Box<dyn std::error::Error>> {
    let root = dir.join("work");
    fs::create_dir(&root)?;
    fs::write(root.join("tracked"), "original")?;
    if git {
        for args in [
            vec!["init", "-q"],
            vec!["add", "tracked"],
            vec!["commit", "-qm", "init"],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&root)
                    .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                    .args(args)
                    .status()?
                    .success()
            );
        }
    }
    fs::write(root.join("tracked"), "edited")?;
    fs::write(root.join("new"), "private")?;
    fs::create_dir(root.join("target"))?;
    fs::write(root.join("target/cache"), "cache")?;
    let mut standby = Store::open(&dir.join("standby"))?;
    capture(&root, evidence(), &mut standby, 5)?;
    Ok(Package::latest(&standby, &evidence().attempt)?.ok_or("missing checkpoint")?)
}

#[test]
fn backup_off() -> Test {
    for git in [false, true] {
        let dir = tempfile::tempdir()?;
        let p = package(dir.path(), git)?;
        let cloud = Backup::default().prepare("home", &p)?;
        assert_eq!(cloud.evidence, evidence());
        assert!(cloud.package.is_none());
        let mut peer = Store::open(&dir.path().join("peer"))?;
        receive(&mut peer, &p)?;
        let out = dir.path().join("restore");
        restore(&peer, &p.checkpoint, &out)?;
        assert_eq!(fs::read(out.join("tracked"))?, b"edited");
        assert_eq!(fs::read(out.join("new"))?, b"private");
        assert!(!out.join("target/cache").exists());
    }
    Ok(())
}

#[test]
fn backup_restore() -> Test {
    let dir = tempfile::tempdir()?;
    let mut p = package(dir.path(), false)?;
    let mut backup = Backup::default();
    backup.consent(Some("chosen"))?;
    let copy = backup.prepare("chosen", &p)?;
    assert!(backup.prepare("other", &p)?.package.is_none());
    let mut replacement = Store::open(&dir.path().join("new"))?;
    assert!(copy.restore_into("other", &mut replacement).is_err());
    copy.restore_into("chosen", &mut replacement)?;
    let out = dir.path().join("restored");
    restore(&replacement, &p.checkpoint, &out)?;
    assert_eq!(fs::read(out.join("new"))?, b"private");
    backup.consent(None)?;
    p.checkpoint.captured_at += 1;
    assert!(backup.prepare("chosen", &p)?.package.is_none());
    let mut corrupt = copy;
    corrupt
        .package
        .as_mut()
        .ok_or("missing backup")?
        .blobs
        .clear();
    assert!(corrupt.restore_into("chosen", &mut replacement).is_err());
    Ok(())
}

#[test]
fn sleep_capture() -> Test {
    let dir = tempfile::tempdir()?;
    let mut p = package(dir.path(), false)?;
    let mut backup = Backup::default();
    backup.consent(Some("home"))?;
    let mut uploads = 0;
    for (boundary, at) in [(Boundary::Turn, 5), (Boundary::Sleep, 7)] {
        p.checkpoint.captured_at = at;
        p.checkpoint.evidence.completed.push(at.to_string());
        let status = backup.capture(boundary, "home", &p, at - 1, at + 1, |_| {
            uploads += 1;
            Ok(at + 12)
        })?;
        assert_eq!(status.recoverable_lag, 2);
        assert!(!status.missed);
        assert_eq!(status.cloud_lag, Some(13));
        p.checkpoint.captured_at += 1;
        backup.capture(boundary, "home", &p, at, at + 1, |_| {
            uploads += 1;
            Ok(at + 13)
        })?;
    }
    assert_eq!(uploads, 2);
    Ok(())
}

#[test]
fn evidence_gap() -> Test {
    let dir = tempfile::tempdir()?;
    let p = package(dir.path(), false)?;
    let copy = Backup::default().prepare("home", &p)?;
    let rebuilt = copy.rebuild(true, &[], EffectOutcome::Uncertain)?;
    assert_eq!(rebuilt.evidence.provider_session, None);
    assert_eq!(rebuilt.evidence.artifacts, Vec::<String>::new());
    assert_eq!(rebuilt.gaps, ["session", "log"]);
    assert_eq!(rebuilt.effect, EffectDecision::HoldForReconciliation);
    assert!(
        copy.rebuild(false, &[], EffectOutcome::ConfirmedSuccess)
            .is_err()
    );
    Ok(())
}
