use super::*;
use orbist_engine::setup::inherited;
use std::fs;

#[test]
fn recovery_rechecks_real_receipts_and_keeps_other_accounts_unchanged() {
    let data = tempfile::tempdir().unwrap();
    let local = Local {
        data: data.path().into(),
        device: "dev".into(),
        project: String::new(),
        logins: vec![
            ("alice".into(), "codex".into()),
            ("bob".into(), "claude".into()),
        ],
    };
    let approve = |name: &str| {
        let files = [(
            ".orbist/config.toml".into(),
            format!("version=1\n[defaults.settings]\nmodel='{name}'").into_bytes(),
        )]
        .into();
        inherited::approve(data.path(), name, &files, &[]).unwrap();
    };
    let check = |action| local.check(action).remove(0);
    let update = |op| check(Some(("alice", op)));
    assert!(local.check(None).is_empty());
    approve("first");
    assert_eq!(check(None).report.unwrap().status(), tr!("Update pending"));
    assert!(!update(Operation::Apply).report.unwrap().drift);
    let config = data.path().join("logins/alice/config.toml");
    fs::remove_file(&config).unwrap();
    assert_eq!(check(None).report.unwrap().status(), tr!("Drift detected"));
    assert!(!update(Operation::Repair).report.unwrap().drift);
    approve("next");
    assert!(update(Operation::Apply).report.unwrap().can_rollback);
    assert_eq!(
        update(Operation::Rollback).report.unwrap().status(),
        tr!("Update pending")
    );
    assert!(fs::read_to_string(&config).unwrap().contains("first"));
    fs::write(&config, "user edits").unwrap();
    assert_eq!(
        check(None).report.unwrap().status(),
        tr!("Review local edits")
    );
    assert!(update(Operation::Repair).failed);
    assert_eq!(fs::read_to_string(&config).unwrap(), "user edits");
    assert!(!data.path().join("logins/bob").exists());
}
