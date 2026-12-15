use super::*;
use serde_json::json;

fn settings() -> AppliedRuntime {
    AppliedRuntime {
        config_revision: 7,
        driver: "codex".into(),
        instance_id: "install-1".into(),
        display_name: Some("Codex CLI".into()),
        cli_version: Some("0.142".into()),
        model: "gpt-6.1-sol".into(),
        model_options: [("effort".into(), json!("high"))].into_iter().collect(),
        environment_id: "worker-2".into(),
        machine_label: Some("Desktop".into()),
        execution_location: ExecutionLocation::Local,
        runtime_mode: "approval-required".into(),
        workspace: Some(Workspace {
            repo: Some("orbist".into()),
            branch: Some("main".into()),
            worktree_path: Some("/repo".into()),
        }),
    }
}

fn capture(run: &AppliedRuntime, account: Option<&str>) -> RuntimeStamp {
    RuntimeStamp::capture(
        run.clone(),
        account,
        "thread-1".into(),
        None,
        "2026-12-15T00:00:00Z".into(),
    )
}

#[test]
fn launch_survives_settings_and_login_changes() -> serde_json::Result<()> {
    let mut run = settings();
    let stamp = capture(&run, Some("jane@example.com"));
    run.config_revision += 1;
    run.cli_version = Some("0.143".into());
    run.workspace = None;
    let next = capture(&run, Some("private-login"));
    assert_ne!(stamp.auth_label(), next.auth_label());
    assert_eq!(
        stamp.format_runtime_short(),
        "Codex CLI 0.142 · gpt-6.1-sol"
    );
    let saved = serde_json::to_value(&stamp)?;
    assert_eq!(saved["configRevision"], 7);
    assert_eq!(saved["workspace"]["branch"], "main");
    assert_eq!(saved["modelOptions"]["effort"], "high");
    assert_eq!(saved["machineLabel"], "Desktop");
    assert_eq!(saved["authLabel"], json!(stamp.auth_label()));
    assert!(!saved.to_string().contains("jane"));
    assert!(!serde_json::to_string(&next)?.contains("private-login"));
    Ok(())
}

#[test]
fn absent_and_blank_versions_are_unknown() {
    let mut run = settings();
    run.display_name = None;
    for version in [None, Some("  ".into())] {
        run.cli_version = version;
        let stamp = capture(&run, Some(" "));
        assert_eq!(stamp.auth_label(), None);
        assert_eq!(stamp.applied().cli_version, None);
        assert_eq!(
            stamp.format_runtime_short(),
            "codex version unknown · gpt-6.1-sol"
        );
    }
}
