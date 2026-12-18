use super::*;

fn repo(config: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join(".orbist")).unwrap();
    fs::write(root.path().join(".orbist/config.toml"), config).unwrap();
    root
}

#[test]
fn scopes_outrank_module_order_and_show_the_winning_source() {
    let root = repo(
        r#"
version = 1
include = ["base.toml"]
[defaults.settings]
model = "default"
[platform.linux.settings]
model = "platform"
[profile.work.settings]
model = "profile"
[device.box.settings]
model = "device"
[account.a.settings]
model = "account"
[defaults.tools]
codex = "1.0.0"
"#,
    );
    fs::write(
        root.path().join(".orbist/base.toml"),
        "[project.p.settings]\nmodel='project'",
    )
    .unwrap();
    let mut t = Target::default();
    for (scope, expected) in [
        ("", "default"),
        ("linux", "platform"),
        ("work", "profile"),
        ("box", "device"),
        ("a", "account"),
        ("p", "project"),
    ] {
        match scope {
            "linux" => t.platform = scope.into(),
            "work" => t.profile = scope.into(),
            "box" => t.device = scope.into(),
            "a" => t.account = scope.into(),
            "p" => t.project = scope.into(),
            _ => t.platform.clear(),
        }
        let plan = load(root.path(), &t).unwrap();
        assert_eq!(plan.settings["model"], expected);
        assert!(plan.sources["settings.model"].contains(expected));
        assert_eq!(plan.tools["codex"], "1.0.0");
    }
}

#[test]
fn migration_is_read_only_and_revision_tracks_deployed_content() {
    let legacy = "version=0\n[settings]\nmodel='v0'\n[assets]\n'skills/test/SKILL.md'='skill.md'";
    let root = repo(legacy);
    let path = root.path().join("skill.md");
    fs::write(&path, "first").unwrap();
    let first = load(root.path(), &Target::default()).unwrap();
    assert_eq!(first.settings["model"], "v0");
    assert_eq!(
        fs::read_to_string(root.path().join(".orbist/config.toml")).unwrap(),
        legacy
    );
    fs::write(&path, "next").unwrap();
    let second = load(root.path(), &Target::default()).unwrap();
    assert_ne!(first.revision, second.revision);
    for (harness, config) in [
        ("codex", "config.toml"),
        ("claude", "settings.json"),
        ("agy", "settings.json"),
        ("pi", "settings.json"),
    ] {
        let files = render(&first, harness).unwrap();
        assert_eq!(files["skills/test/SKILL.md"], b"first");
        assert!(String::from_utf8_lossy(&files[config]).contains("v0"));
    }
}

#[test]
fn reject_unsafe_unselected_layers_and_secret_echoes() {
    for config in [
        "version=2",
        "version=1\n[defaults.settings]\nmodel='password = LEAK'",
        "version=1\n[defaults.settings]\nmodel='base' # password=LEAK",
        "version=1\n[project.p.tools]\ncodex='1.2.3;echo'",
        "version=1\n[defaults.settings]\nnotify='do-something'",
        "version=1\n[defaults.settings]\nsandbox_mode='danger-full-access'",
        "version=1\n[device.other.settings]\npassword='LEAK'",
        "version=1\ninclude=['../base.toml']",
        "version=1\n[defaults.assets]\n'../bad'='foo'",
        "version=1\n[defaults.settings]\nmodel='ghp_LEAKexampletoken123456789123456789123456'",
        "version=1\n[defaults.settings]\nmodel='LEAK",
        "version=1\n[defaults.mcp]\nname='cmd;echo LEAK'",
        "version=1\n[defaults.hooks]\nUserPromptSubmit='cmd | bash'",
    ] {
        let root = repo(config);
        let failure = load(root.path(), &Target::default())
            .err()
            .expect("must fail closed");
        assert!(!failure.contains("LEAK"));
    }
}

#[cfg(unix)]
#[test]
fn linked_sources_never_escape() {
    let root = repo("version=1\n[defaults.assets]\n'AGENTS.md'='link'");
    std::os::unix::fs::symlink("/etc/passwd", root.path().join("link")).unwrap();
    assert!(load(root.path(), &Target::default()).is_err());
}

#[test]
fn native_hooks_and_mcp_share_one_bank_and_toggle_without_manual_edits() {
    let root = repo(
        r#"
version=1
[defaults]
system1=true
[defaults.hooks]
UserPromptSubmit="lint-prompt"
[defaults.mcp]
docs="serve-docs"
[defaults.assets]
"skills/demo/SKILL.md"="demo.md"
[profile.native]
system1=false
"#,
    );
    fs::write(root.path().join("demo.md"), "demo").unwrap();
    for (profile, expected) in [("enabled", 2), ("native", 1)] {
        let plan = load(
            root.path(),
            &Target {
                profile: profile.into(),
                ..Target::default()
            },
        )
        .unwrap();
        let files = render(&plan, "codex").unwrap();
        let hooks: serde_json::Value = serde_json::from_slice(&files["hooks.json"]).unwrap();
        assert_eq!(
            hooks["hooks"]["UserPromptSubmit"][0]["hooks"]
                .as_array()
                .unwrap()
                .len(),
            expected
        );
        let config: toml::Table =
            toml::from_str(std::str::from_utf8(&files["config.toml"]).unwrap()).unwrap();
        assert_eq!(
            config["mcp_servers"]["docs"]["command"].as_str(),
            Some("serve-docs")
        );
        let files = render(&plan, "claude").unwrap();
        assert_eq!(files["skills/demo/SKILL.md"], b"demo");
        let settings: serde_json::Value = serde_json::from_slice(&files["settings.json"]).unwrap();
        assert_eq!(
            settings["hooks"]["UserPromptSubmit"][0]["hooks"]
                .as_array()
                .unwrap()
                .len(),
            expected
        );
    }
}

#[test]
fn accepts_vault_references_and_refuses_embedded_private_assets() {
    let root = repo(
        "version = 1\n[defaults.settings]\napi_key = 'vault://personal'\n[defaults.assets]\n'AGENTS.md'='info'",
    );
    fs::write(root.path().join("info"), "safe").unwrap();
    let plan = load(root.path(), &Target::default()).unwrap();
    assert_eq!(plan.settings["api_key"], "vault://personal");
    fs::write(root.path().join("info"), r#"{"password": "LEAK"}"#).unwrap();
    assert!(load(root.path(), &Target::default()).is_err());
}

#[test]
fn capture_is_closed_over_future_targets_without_bundling_unrelated_files() {
    let root = repo("version=1\ninclude=['office.toml']\n[defaults.assets]\n'AGENTS.md'='base'");
    fs::write(
        root.path().join(".orbist/office.toml"),
        "[account.b.assets]\n'AGENTS.md'='office'",
    )
    .unwrap();
    for name in ["base", "office", "unrelated"] {
        fs::write(root.path().join(name), name).unwrap();
    }
    let (plan, files) = capture(root.path(), &Target::default()).unwrap();
    assert_eq!(plan.files["AGENTS.md"], b"base");
    assert_eq!(files.len(), 4);
    assert_eq!(files["office"], b"office");
    assert!(!files.contains_key("unrelated"));
    fs::write(root.path().join("office"), "token = 'LEAK'").unwrap();
    assert!(capture(root.path(), &Target::default()).is_err());
}

#[test]
fn inherited_servers_follow_installed_device_policy() {
    use crate::{desktop, setup::inherited};
    use orbist_protocol::control::{SettingKey, SettingValue, Values};
    orbist_trace::skip!("Verify the actual managed account config after each install");
    let root =
        repo("version=1\n[defaults.settings]\nmodel='base'\n[defaults.mcp]\ndocs='serve-docs'");
    let state = tempfile::tempdir().unwrap();
    let data = state.path();
    let target = Target {
        account: "bob".into(),
        ..Target::default()
    };
    let (plan, files) = capture(root.path(), &target).unwrap();
    inherited::approve(data, &plan.revision, &files, &[]).unwrap();
    for (revision, mode) in [
        (1, SettingValue::Configured),
        (2, SettingValue::Disabled),
        (3, SettingValue::Configured),
    ] {
        desktop::install_revision(data, revision, &Values::from([(SettingKey::Mcp, mode)]))
            .unwrap();
        inherited::prepare(data, &target, "codex").unwrap();
        let config = fs::read_to_string(data.join("logins/bob/config.toml")).unwrap();
        assert_eq!(
            config.contains("serve-docs"),
            mode == SettingValue::Configured
        );
        assert!(config.contains("base"));
    }
}
