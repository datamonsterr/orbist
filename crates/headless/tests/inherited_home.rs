#![allow(clippy::unwrap_used)]

use std::{fs, process::Command};

#[test]
fn inherited_account_preview_apply_repair_and_rollback() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    fs::create_dir_all(repo.join(".orbist")).unwrap();
    let run = |action: &str, extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_orbist-headless"))
            .current_dir(root.path())
            .args([
                "config",
                action,
                "--repo",
                "repo",
                "--store",
                "state",
                "--account",
                "alice",
                "--json",
            ])
            .args(extra)
            .output()
            .unwrap()
    };
    let check = |action: &str, extra: &[&str]| {
        let out = run(action, extra);
        assert!(
            out.status.success(),
            "{action}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let config = repo.join(".orbist/config.toml");
    fs::write(&config, "version=1\n[defaults.settings]\nmodel='base'\n[account.alice.settings]\nmodel='override'\n").unwrap();
    check("validate", &[]);
    assert_eq!(check("explain", &[])["settings"]["model"], "override");
    check("diff", &[]);
    let file = root.path().join("state/logins/alice/config.toml");
    assert!(!file.exists());
    assert!(!run("apply", &[]).status.success());
    check("apply", &["--trust"]);
    assert!(fs::read_to_string(&file).unwrap().contains("override"));
    fs::remove_file(&file).unwrap();
    check("doctor", &[]);
    check("repair", &["--trust"]);
    assert!(file.exists());
    fs::write(config, "version=1\n[defaults.settings]\nmodel='new'\n").unwrap();
    check("apply", &["--trust"]);
    assert!(fs::read_to_string(&file).unwrap().contains("new"));
    check("rollback", &[]);
    assert!(fs::read_to_string(file).unwrap().contains("override"));
}

#[test]
fn follow_only_deploys_committed_main() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    fs::create_dir_all(repo.join(".orbist")).unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .current_dir(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "-b", "main"]);
    let file = repo.join(".orbist/config.toml");
    fs::write(&file, "version=1\n[defaults.settings]\nmodel='approved'").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "user.name=test",
        "commit",
        "-m",
        "approved",
    ]);
    fs::write(file, "version=1\n[defaults.settings]\nmodel='unreviewed'").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_orbist-headless"))
        .current_dir(root.path())
        .args([
            "config", "follow", "--once", "--trust", "--repo", "repo", "--store", "state",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        fs::read_to_string(root.path().join("state/logins/default/config.toml"))
            .unwrap()
            .contains("approved")
    );
}

#[test]
fn a_new_account_inherits_from_the_approved_copy_only() {
    use orbist_engine::setup::{home::Target, inherited};
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    fs::create_dir_all(repo.join(".orbist")).unwrap();
    let file = repo.join(".orbist/config.toml");
    fs::write(
        &file,
        "version=1\n[defaults.settings]\nmodel='base'\n[account.bob.settings]\nmodel='approved'",
    )
    .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_orbist-headless"))
        .current_dir(root.path())
        .args([
            "config",
            "apply",
            "--inherit",
            "--trust",
            "--repo",
            "repo",
            "--store",
            "state",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    fs::remove_dir_all(repo).unwrap();
    let state = root.path().join("state");
    let target = Target {
        account: "bob".into(),
        ..Target::default()
    };
    inherited::prepare(&state, &target, "codex").unwrap();
    assert!(
        fs::read_to_string(state.join("logins/bob/config.toml"))
            .unwrap()
            .contains("approved")
    );
}

#[test]
fn managed_routing_uses_native_skill_metadata_and_restores_native_discovery() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(".orbist");
    fs::create_dir(&dir).unwrap();
    fs::write(
        root.path().join("guide.md"),
        "---\nname: lint\ndescription: Check formatting\n---\nPrivate instructions",
    )
    .unwrap();
    for enabled in [true, false] {
        fs::write(dir.join("config.toml"),format!("version=1\n[defaults]\nsystem1={enabled}\n[defaults.assets]\n'skills/lint/SKILL.md'='guide.md'")).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_orbist-headless"))
            .current_dir(root.path())
            .args(["config", "apply", "--trust", "--store", "state"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let login = root.path().join("state/logins/default");
        let index = login.join(".orbist/skills.json");
        assert_eq!(index.exists(), enabled);
        assert!(login.join("skills/lint/SKILL.md").exists());
        if enabled {
            let bank: orbist_system1::Bank =
                serde_json::from_slice(&fs::read(index).unwrap()).unwrap();
            let selected = orbist_system1::select(&bank, "lint this", None, 1024);
            assert_eq!(selected[0].description, "Check formatting");
        }
    }
}
