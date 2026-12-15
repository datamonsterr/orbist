#![allow(clippy::unwrap_used)]
use orbist_engine::execution::{
    self, Harness, Opening, edit_setting, native_launch, setting, system1,
};
use orbist_store::Store;
use orbist_system1::{Config, Overrides, Scope, preset};

#[test]
fn upgrade_decision_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&tmp.path().join("settings")).unwrap();
    edit_setting(&mut db, "decisions", 0, "existing").unwrap();
    let scope = Scope::Computer {
        machine: "desk".into(),
    };
    for _ in 0..2 {
        assert_eq!(
            system1::read(&db, &scope).unwrap().effective,
            Config::default()
        );
    }
    let name = system1::name(&scope);
    system1::edit(
        &mut db,
        &scope,
        0,
        0,
        &Overrides {
            terse: Some(true),
            ..Overrides::default()
        },
        true,
    )
    .unwrap()
    .unwrap();
    edit_setting(&mut db, &name, 1, r#"{"version":2,"unknown":"value"}"#).unwrap();
    let future = setting(&db, &name).unwrap();
    assert!(system1::read(&db, &scope).unwrap().effective.terse);
    assert!(system1::edit(&mut db, &scope, 2, 2, &Overrides::default(), true).is_err());
    assert_eq!(setting(&db, &name).unwrap(), future);
    assert_eq!(
        setting(&db, "decisions").unwrap().value.as_deref(),
        Some("existing")
    );
}
#[test]
fn append_preset_once() {
    let cfg = Config {
        terse: true,
        ..Config::default()
    };
    let first = execution::system1_context(&cfg, None, "task", "original");
    let again = execution::system1_context(&cfg, None, "steer", &first);
    assert_eq!(first, again);
    let root = std::path::Path::new(".");
    let launch = native_launch(Harness::Claude, root)
        .unwrap()
        .instructed(Harness::Claude, &first)
        .resuming(Harness::Claude, "session")
        .instructed(Harness::Claude, &again);
    assert_eq!(launch.arguments.join(" ").matches(preset(true)).count(), 1);
    let mut opening = Opening::in_directory(root);
    opening.instructions = Some(&first);
    opening.resume = Some("session");
    assert_eq!(
        opening.acp_params()["_meta"]["antigravity"]["systemPrompt"]["append"],
        format!("original\n{}", preset(true))
    );
    assert_eq!(
        execution::system1_context(&Config::default(), None, "task", "original"),
        "original"
    );
}

#[test]
fn project_edits_compare_the_inherited_revision() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&tmp.path().join("db")).unwrap();
    let computer = Scope::Computer {
        machine: "desk".into(),
    };
    let project = Scope::Project {
        machine: "desk".into(),
        project: "project/23".into(),
    };
    let defaults = Overrides {
        terse: Some(true),
        ..Overrides::default()
    };
    system1::edit(&mut db, &computer, 0, 0, &defaults, true)
        .unwrap()
        .unwrap();
    let disabled = Overrides {
        terse: Some(false),
        ..Overrides::default()
    };
    assert!(
        system1::edit(&mut db, &project, 0, 0, &disabled, true)
            .unwrap()
            .is_err()
    );
    let pending = system1::edit(&mut db, &project, 0, 1, &disabled, false)
        .unwrap()
        .unwrap();
    assert!(pending.effective.terse);
    assert_eq!(pending.overrides.terse, Some(false));
    let receipt = execution::pending_setting(&db, &system1::name(&project))
        .unwrap()
        .unwrap();
    execution::acknowledge_setting(&mut db, &receipt).unwrap();
    assert!(!system1::read(&db, &project).unwrap().effective.terse);
    let cleared = system1::edit(&mut db, &project, 1, 1, &Overrides::default(), true)
        .unwrap()
        .unwrap();
    assert!(cleared.effective.terse);
}

#[test]
fn ignore_unknown_acknowledgment() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&tmp.path().join("db")).unwrap();
    let scope = Scope::Computer {
        machine: "desk".into(),
    };
    system1::edit(
        &mut db,
        &scope,
        0,
        0,
        &Overrides {
            terse: Some(true),
            ..Overrides::default()
        },
        false,
    )
    .unwrap()
    .unwrap();
    let mut receipt = execution::pending_setting(&db, &system1::name(&scope))
        .unwrap()
        .unwrap();
    receipt.value = r#"{"version":2}"#.into();
    execution::acknowledge_setting(&mut db, &receipt).unwrap();
    assert_eq!(system1::read(&db, &scope).unwrap().applied_revision, 0);
}

#[test]
fn keep_only_approved_skill_metadata() {
    use orbist_system1::{Bank, Skill};
    let tmp = tempfile::tempdir().unwrap();
    let scope = Scope::Computer {
        machine: "local".into(),
    };
    let mut bank = Bank {
        version: 1,
        skills: vec![Skill {
            id: "lint".into(),
            description: "Check formatting".into(),
            keywords: vec!["lint".into()],
            category: "rust".into(),
        }],
    };
    system1::index(tmp.path(), &scope, &bank).unwrap();
    assert_eq!(system1::bank(tmp.path(), &scope), Some(bank.clone()));
    bank.skills[0].description = "/private/skill".into();
    assert!(system1::index(tmp.path(), &scope, &bank).is_err());
    assert_ne!(system1::bank(tmp.path(), &scope), Some(bank));
}
