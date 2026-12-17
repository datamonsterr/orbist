use super::{git_command, migrate};
use std::{fs, process::Command};

fn track(source: &std::path::Path) {
    for args in [vec!["init", "-q"], vec!["add", "."]] {
        assert!(
            Command::new("git")
                .env("GIT_ALLOW_PROTOCOL", "https:ssh:file")
                .env("GIT_TERMINAL_PROMPT", "0")
                .args(args)
                .current_dir(source)
                .status()
                .unwrap()
                .success()
        );
    }
}

#[test]
fn local_import_warns_and_only_adopts_safe_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    let destination = tmp.path().join("new");
    fs::create_dir_all(source.join(".codex")).unwrap();
    let original =
        "model='safe'\napi_key='private-value'\n[projects.unsafe]\ntrust_level='trusted'\n";
    fs::write(source.join(".codex/config.toml"), original).unwrap();
    fs::write(source.join(".codex/auth.json"), "private-value").unwrap();
    let preview = migrate(&source, &destination, true, false, false).unwrap();
    assert!(preview["warning"].is_string());
    assert!(!preview.to_string().contains("private-value"));
    assert!(migrate(&source, &destination, true, true, false).is_err());
    assert!(!destination.exists());
    migrate(&source, &destination, true, true, true).unwrap();
    let config = fs::read_to_string(destination.join(".orbist/config.toml")).unwrap();
    assert!(config.contains("safe"));
    assert!(!config.contains("private-value") && !config.contains("trust_level"));
    assert!(!destination.join(".codex/auth.json").exists());
    assert_eq!(
        fs::read_to_string(source.join(".codex/config.toml")).unwrap(),
        original
    );
}

#[test]
fn agent_home_keeps_layout_without_links_scripts_running_or_overwrites() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    let destination = tmp.path().join("new");
    for dir in ["manifest", "skills/demo", "scripts", "templates"] {
        fs::create_dir_all(source.join(dir)).unwrap();
    }
    fs::write(source.join("manifest/tools.json"), "{}").unwrap();
    fs::write(source.join("skills/demo/SKILL.md"), "Useful").unwrap();
    fs::write(
        source.join("templates/unsafe.toml"),
        "token = 'private-value'",
    )
    .unwrap();
    fs::write(source.join("scripts/setup.sh"), "exit 1").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("../manifest", source.join("skills/link")).unwrap();
    track(&source);
    fs::write(source.join("templates/untracked.txt"), "private-note").unwrap();
    let preview = migrate(&source, &destination, false, false, false).unwrap();
    assert!(!destination.exists());
    assert!(!preview.to_string().contains("private-value"));
    migrate(&source, &destination, false, true, false).unwrap();
    assert!(destination.join("manifest/tools.json").is_file());
    assert!(destination.join("scripts/setup.sh").is_file());
    assert!(!destination.join("templates/unsafe.toml").exists());
    assert!(!destination.join("templates/untracked.txt").exists());
    assert!(!destination.join("skills/link").exists());
    let config = fs::read_to_string(destination.join(".orbist/config.toml")).unwrap();
    assert!(config.contains("skills/demo/SKILL.md"));
    assert!(!config.contains("setup.sh"));
    fs::write(destination.join("scripts/setup.sh"), "edited").unwrap();
    assert!(migrate(&source, &destination, false, true, false).is_err());
    assert_eq!(
        fs::read_to_string(destination.join("scripts/setup.sh")).unwrap(),
        "edited"
    );
    assert!(migrate(&source, &source.join("new"), false, true, false).is_err());
}

#[cfg(unix)]
#[test]
fn local_linked_sources_and_skill_runtime_do_not_cross_the_boundary() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    let destination = tmp.path().join("new");
    fs::create_dir_all(source.join(".claude/skills/test")).unwrap();
    fs::create_dir_all(tmp.path().join("outside")).unwrap();
    fs::write(tmp.path().join("outside/config.toml"), "model='untrusted'").unwrap();
    std::os::unix::fs::symlink(tmp.path().join("outside"), source.join(".codex")).unwrap();
    fs::write(source.join(".claude/skills/test/SKILL.md"), "safe skill").unwrap();
    fs::write(
        source.join(".claude/skills/test/settings.json"),
        r#"{"apiKey":"private-example"}"#,
    )
    .unwrap();
    fs::write(source.join(".claude/skills/test/activity.jsonl"), "private").unwrap();
    migrate(&source, &destination, true, true, true).unwrap();
    let config = fs::read_to_string(destination.join(".orbist/config.toml")).unwrap();
    assert!(!config.contains("untrusted"));
    assert!(config.contains("skills/test/SKILL.md"));
    assert!(
        !destination
            .join(".claude/skills/test/settings.json")
            .exists()
    );
    assert!(
        !destination
            .join(".claude/skills/test/activity.jsonl")
            .exists()
    );
}

#[test]
fn agent_home_bank_and_tool_pins_use_native_locations_without_install_recipes() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    let destination = tmp.path().join("new");
    let skill = "skills/bank/demo";
    for dir in [
        "manifest",
        "config/codex",
        "skills/bank/demo/references",
        "skills/bank/demo/scripts",
    ] {
        fs::create_dir_all(source.join(dir)).unwrap();
    }
    for (name, content) in [
        ("manifest/mcp.json", "{}"),
        (
            "manifest/tools.json",
            r#"{"tools":[{"name":"codex","version":"1.2.3","install":"echo do-not-run"},{"name":"curl","version":"2.3.4"},{"name":"agy","version":"; echo unsafe"}]}"#,
        ),
        ("config/codex/config.toml.tmpl", "model = '${MODEL}'"),
        ("skills/manifest.json", "{}"),
        ("skills/bank/demo/SKILL.md", "read references/help.md"),
        ("skills/bank/demo/references/help.md", "help"),
        ("skills/bank/demo/scripts/run.sh", "exit 1"),
    ] {
        fs::write(source.join(name), content).unwrap();
    }
    track(&source);
    migrate(&source, &destination, false, true, false).unwrap();
    assert!(destination.join("config/codex/config.toml.tmpl").is_file());
    assert!(destination.join("skills/manifest.json").is_file());
    assert!(destination.join("manifest/mcp.json").is_file());
    assert!(destination.join(skill).join("scripts/run.sh").is_file());
    let plan =
        crate::setup::home::load(&destination, &crate::setup::home::Target::default()).unwrap();
    assert_eq!(
        plan.tools,
        std::collections::BTreeMap::from([("codex".into(), "1.2.3".into())])
    );
    assert_eq!(
        plan.assets["skills/demo/SKILL.md"],
        "skills/bank/demo/SKILL.md"
    );
    assert_eq!(
        plan.assets["skills/demo/references/help.md"],
        "skills/bank/demo/references/help.md"
    );
    assert_eq!(plan.assets.len(), 2);
}

#[test]
fn index_inspection_restricts_git_protocols_and_prompts() {
    let git = git_command();
    let envs: Vec<_> = git.get_envs().collect();
    for (key, value) in [
        ("GIT_ALLOW_PROTOCOL", "https:ssh:file"),
        ("GIT_TERMINAL_PROMPT", "0"),
    ] {
        assert!(
            envs.iter()
                .any(|(k, v)| *k == key && *v == Some(std::ffi::OsStr::new(value))),
            "{key}"
        );
    }
}
