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
    let check = || local.check(None).remove(0);
    let update = |op| {
        local
            .check(Some(("alice", op, &check().report.unwrap())))
            .remove(0)
    };
    assert!(local.check(None).is_empty());
    approve("first");
    assert_eq!(check().report.unwrap().status(), tr!("Update pending"));
    assert!(!update(Operation::Apply).report.unwrap().drift);
    let config = data.path().join("logins/alice/config.toml");
    fs::remove_file(&config).unwrap();
    assert_eq!(check().report.unwrap().status(), tr!("Drift detected"));
    assert!(!update(Operation::Repair).report.unwrap().drift);
    approve("previewed");
    let previous = check().report.unwrap();
    assert!(previous.actions().contains(&Operation::Apply));
    approve("next");
    assert!(
        local
            .check(Some(("alice", Operation::Apply, &previous)))
            .remove(0)
            .failed
    );
    assert!(fs::read_to_string(&config).unwrap().contains("first"));
    assert!(update(Operation::Apply).report.unwrap().can_rollback);
    assert_eq!(
        update(Operation::Rollback).report.unwrap().status(),
        tr!("Update pending")
    );
    assert!(fs::read_to_string(&config).unwrap().contains("first"));
    fs::write(&config, "user edits").unwrap();
    assert_eq!(check().report.unwrap().status(), tr!("Review local edits"));
    assert!(update(Operation::Repair).failed);
    assert_eq!(fs::read_to_string(&config).unwrap(), "user edits");
    assert!(!data.path().join("logins/bob").exists());
}

#[test]
fn inspection_explains_project_precedence_without_applying() {
    let data = tempfile::tempdir().unwrap();
    let local = Local {
        data: data.path().into(),
        device: "studio".into(),
        project: "orbist".into(),
        logins: vec![("alice".into(), "codex".into())],
    };
    let files = [(
        ".orbist/config.toml".into(),
        b"version=1\n[defaults.settings]\nmodel='base'\n[project.orbist.settings]\nmodel='chosen'"
            .to_vec(),
    )]
    .into();
    inherited::approve(data.path(), "first", &files, &[]).unwrap();
    let reading = local.check(None).remove(0);
    assert_eq!(
        reading.settings.unwrap(),
        [(
            "settings.model = chosen".to_owned(),
            ".orbist/config.toml:project.orbist".to_owned()
        )]
    );
    assert!(!data.path().join("logins/alice").exists());
}
