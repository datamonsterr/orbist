#![allow(clippy::unwrap_used, clippy::panic)]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use orbist_engine::setup::{
    BindingPolicy, ConsentKind, DriftEntry, DriftOutcome, DriftPolicy, HoldReason,
    HostPackageManager, LayerSource, LayerSpec, ManagedKind, PermissionExpectation,
    PlatformSubstitution, ReadinessFailure, ReadinessSpec, ReadinessVerifier, RollbackOutcome,
    SessionState, SetupError, SetupGrants, SetupSession, SetupStep, StepScope, StepStatus,
    TargetOs, ToolSpec, VersionExpectation, reconcile_drift, resolve_template, sha256_bytes,
};
use orbist_policy::Permission;
use tempfile::TempDir;

const FMT_TOOL: &[u8] = b"#!/bin/sh\necho fmt-1.2.0\n";
const LINT_TOOL: &[u8] = b"#!/bin/sh\necho lint-2.0.0\n";

#[derive(Default)]
struct RecordingHostPackages {
    installed: BTreeMap<String, String>,
    calls: Vec<(String, String)>,
}

impl HostPackageManager for RecordingHostPackages {
    fn installed(&self, name: &str) -> Option<String> {
        self.installed.get(name).cloned()
    }

    fn install(&mut self, name: &str, version: &str) -> Result<(), SetupError> {
        self.calls.push((name.to_owned(), version.to_owned()));
        self.installed.insert(name.to_owned(), version.to_owned());
        Ok(())
    }
}

struct StubVerifier {
    versions: BTreeMap<String, String>,
    deny_permission_for: BTreeSet<PathBuf>,
    project_check: Result<(), String>,
}

impl StubVerifier {
    fn passing(versions: BTreeMap<String, String>) -> Self {
        Self {
            versions,
            deny_permission_for: BTreeSet::new(),
            project_check: Ok(()),
        }
    }
}

impl ReadinessVerifier for StubVerifier {
    fn tool_version(&self, name: &str) -> Option<String> {
        self.versions.get(name).cloned()
    }

    fn check_permissions(&self, path: &Path, _require_executable: bool) -> bool {
        !self.deny_permission_for.contains(path)
    }

    fn run_project_check(&mut self, _name: &str) -> Result<(), String> {
        self.project_check.clone()
    }
}

#[test]
fn template_layers() {
    let mut template = LayerSpec::default();
    template.settings.insert("editor".into(), "vim".into());
    template.settings.insert("shell".into(), "bash".into());
    template.permissions.insert("system_install".into(), Permission::Allow);
    template.tools.insert(
        "fmt".into(),
        ToolSpec {
            version: "1.2.0".into(),
            scope: StepScope::LocalWorkspace,
            platform_names: BTreeMap::from([
                (TargetOs::MacOs, "fmt-darwin".into()),
                (TargetOs::Linux, "fmt-linux".into()),
                (TargetOs::Windows, "fmt-win.exe".into()),
            ]),
        },
    );
    template.tools.insert(
        "pkg-mgr".into(),
        ToolSpec {
            version: "1.0.0".into(),
            scope: StepScope::LocalWorkspace,
            platform_names: BTreeMap::from([
                (TargetOs::MacOs, "brew".into()),
                (TargetOs::Linux, "apt".into()),
            ]),
        },
    );

    let mut machine = LayerSpec::default();
    machine.settings.insert("editor".into(), "hx".into());
    machine.settings.insert("telemetry".into(), "off".into());

    let mut project = LayerSpec::default();
    project.settings.insert("editor".into(), "zed".into());
    project.settings.insert("unsafe_mode".into(), "on".into());
    project.permissions.insert("system_install".into(), Permission::Allow);
    project.tools.insert(
        "forbidden-tool".into(),
        ToolSpec {
            version: "0.1.0".into(),
            scope: StepScope::LocalWorkspace,
            platform_names: BTreeMap::from([
                (TargetOs::MacOs, "forbidden-tool".into()),
                (TargetOs::Linux, "forbidden-tool".into()),
                (TargetOs::Windows, "forbidden-tool".into()),
            ]),
        },
    );

    let policy = BindingPolicy {
        denied_settings: BTreeSet::from(["unsafe_mode".into()]),
        denied_tools: BTreeSet::from(["forbidden-tool".into()]),
        allow_system_installs: false,
        permission_ceilings: BTreeMap::from([("system_install".into(), Permission::Deny)]),
    };

    for (os, expected_fmt, expected_pkg) in [
        (TargetOs::MacOs, "fmt-darwin", Some("brew")),
        (TargetOs::Linux, "fmt-linux", Some("apt")),
        (TargetOs::Windows, "fmt-win.exe", None),
    ] {
        let resolved = resolve_template(os, &template, &machine, &project, &policy);
        assert_eq!(resolved.os, os);

        let editor = &resolved.settings["editor"];
        assert_eq!(editor.value.as_deref(), Some("zed"));
        assert_eq!(editor.winner, Some(LayerSource::Project));
        assert_eq!(editor.overrides.len(), 2);
        assert_eq!(editor.held, None);

        let shell = &resolved.settings["shell"];
        assert_eq!(shell.value.as_deref(), Some("bash"));
        assert_eq!(shell.winner, Some(LayerSource::Template));

        let telemetry = &resolved.settings["telemetry"];
        assert_eq!(telemetry.value.as_deref(), Some("off"));
        assert_eq!(telemetry.winner, Some(LayerSource::Machine));

        let unsafe_mode = &resolved.settings["unsafe_mode"];
        assert_eq!(unsafe_mode.value, None);
        assert!(matches!(
            unsafe_mode.held,
            Some(HoldReason::PolicyRestricted { .. })
        ));

        let perm = &resolved.permissions["system_install"];
        assert_eq!(perm.effective, Permission::Deny);
        assert!(perm.policy_clamped);

        let fmt = &resolved.tools["fmt"];
        assert_eq!(fmt.native_name.as_deref(), Some(expected_fmt));
        assert_eq!(fmt.held, None);
        assert_eq!(
            fmt.substitution,
            Some(PlatformSubstitution {
                logical: "fmt".into(),
                native: expected_fmt.into(),
                os,
            })
        );

        let forbidden = &resolved.tools["forbidden-tool"];
        assert!(matches!(
            forbidden.held,
            Some(HoldReason::PolicyRestricted { .. })
        ));

        let pkg = &resolved.tools["pkg-mgr"];
        match expected_pkg {
            Some(native) => {
                assert_eq!(pkg.native_name.as_deref(), Some(native));
                assert_eq!(pkg.held, None);
                assert_eq!(
                    pkg.substitution,
                    Some(PlatformSubstitution {
                        logical: "pkg-mgr".into(),
                        native: native.into(),
                        os,
                    })
                );
            }
            None => {
                assert_eq!(pkg.native_name, None);
                assert!(matches!(
                    pkg.held,
                    Some(HoldReason::UnsupportedPlatform { os: TargetOs::Windows, .. })
                ));
                assert!(resolved.held_steps.iter().any(|(name, reason)| {
                    name == "pkg-mgr"
                        && matches!(
                            reason,
                            HoldReason::UnsupportedPlatform {
                                os: TargetOs::Windows,
                                ..
                            }
                        )
                }));
            }
        }
    }
}

#[test]
fn isolate_install() {
    let workspace = TempDir::new().unwrap();
    let mut host = RecordingHostPackages::default();

    let steps = vec![
        SetupStep::LocalTool {
            id: "install-fmt".into(),
            name: "fmt".into(),
            version: "1.2.0".into(),
            sha256: sha256_bytes(FMT_TOOL),
            content: FMT_TOOL.to_vec(),
        },
        SetupStep::HostPackage {
            id: "install-ripgrep".into(),
            name: "ripgrep".into(),
            version: "14.1.0".into(),
        },
        SetupStep::LocalTool {
            id: "install-lint".into(),
            name: "lint".into(),
            version: "2.0.0".into(),
            sha256: sha256_bytes(LINT_TOOL),
            content: LINT_TOOL.to_vec(),
        },
    ];

    let mut session = SetupSession::new("setup-1", TargetOs::Linux, workspace.path(), steps);
    let mut grants = SetupGrants::local_only();

    let progress = session.apply_all(&grants, &mut host).unwrap();
    assert_eq!(progress.completed, 2);
    assert_eq!(progress.held, 1);
    assert_eq!(session.state, SessionState::Paused);
    assert!(host.calls.is_empty());

    let fmt_path = workspace.path().join(".orbist/tools/fmt-1.2.0");
    let lint_path = workspace.path().join(".orbist/tools/lint-2.0.0");
    assert_eq!(fs::read(&fmt_path).unwrap(), FMT_TOOL);
    assert_eq!(fs::read(&lint_path).unwrap(), LINT_TOOL);
    assert_eq!(
        session.records["install-ripgrep"].status,
        StepStatus::Held(HoldReason::ConsentRequired(ConsentKind::SystemPrivilege))
    );

    grants.grant_consent("install-ripgrep", ConsentKind::SystemPrivilege);
    let resumed = session.resume(&grants, &mut host).unwrap();
    assert_eq!(resumed.completed, 3);
    assert_eq!(resumed.held, 0);
    assert_eq!(host.calls, vec![("ripgrep".into(), "14.1.0".into())]);
    assert_eq!(session.records["install-fmt"].executions, 1);
    assert_eq!(session.records["install-lint"].executions, 1);
    assert_eq!(session.records["install-ripgrep"].executions, 1);

    let mut bad_name_session = SetupSession::new(
        "setup-bad-name",
        TargetOs::Linux,
        workspace.path(),
        vec![SetupStep::LocalTool {
            id: "escape-name".into(),
            name: "../escape".into(),
            version: "1.0.0".into(),
            sha256: sha256_bytes(FMT_TOOL),
            content: FMT_TOOL.to_vec(),
        }],
    );
    assert!(matches!(
        bad_name_session.apply_all(&grants, &mut host),
        Err(SetupError::PathEscape(_))
    ));

    #[cfg(unix)]
    {
        let outside = TempDir::new().unwrap();
        let outside_file = outside.path().join("victim");
        fs::write(&outside_file, b"original").unwrap();

        let escaped_ws = TempDir::new().unwrap();
        let tools_dir = escaped_ws.path().join(".orbist/tools");
        fs::create_dir_all(&tools_dir).unwrap();
        std::os::unix::fs::symlink(&outside_file, tools_dir.join("fmt-1.2.0")).unwrap();

        let mut escaped_session = SetupSession::new(
            "setup-escape-link",
            TargetOs::Linux,
            escaped_ws.path(),
            vec![SetupStep::LocalTool {
                id: "install-fmt".into(),
                name: "fmt".into(),
                version: "1.2.0".into(),
                sha256: sha256_bytes(FMT_TOOL),
                content: FMT_TOOL.to_vec(),
            }],
        );
        assert!(matches!(
            escaped_session.apply_all(&grants, &mut host),
            Err(SetupError::PathEscape(_))
        ));
        assert_eq!(fs::read(&outside_file).unwrap(), b"original");

        let dir_escape_ws = TempDir::new().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir_escape_ws.path().join(".orbist")).unwrap();
        let mut dir_escape_session = SetupSession::new(
            "setup-dir-escape",
            TargetOs::Linux,
            dir_escape_ws.path(),
            vec![SetupStep::LocalTool {
                id: "install-fmt".into(),
                name: "fmt".into(),
                version: "1.2.0".into(),
                sha256: sha256_bytes(FMT_TOOL),
                content: FMT_TOOL.to_vec(),
            }],
        );
        assert!(matches!(
            dir_escape_session.apply_all(&grants, &mut host),
            Err(SetupError::PathEscape(_))
        ));
    }

    let reconcile_ws = TempDir::new().unwrap();
    let tools_dir = reconcile_ws.path().join(".orbist/tools");
    fs::create_dir_all(&tools_dir).unwrap();
    fs::write(tools_dir.join("fmt-1.2.0"), FMT_TOOL).unwrap();

    let mut interrupted = SetupSession::new(
        "setup-reconcile",
        TargetOs::Linux,
        reconcile_ws.path(),
        vec![SetupStep::LocalTool {
            id: "install-fmt".into(),
            name: "fmt".into(),
            version: "1.2.0".into(),
            sha256: sha256_bytes(FMT_TOOL),
            content: FMT_TOOL.to_vec(),
        }],
    );
    interrupted.mark_in_flight("install-fmt", None).unwrap();
    let after_resume = interrupted.resume(&grants, &mut host).unwrap();
    assert_eq!(after_resume.completed, 1);
    let rec = &interrupted.records["install-fmt"];
    assert_eq!(rec.status, StepStatus::Completed);
    assert_eq!(rec.executions, 0);
    assert!(rec.receipt.as_ref().unwrap().reconciled);
}

#[test]
fn rollback_owned() {
    let workspace = TempDir::new().unwrap();
    let mut host = RecordingHostPackages::default();

    let profile_path = workspace.path().join("profile.env");
    fs::write(&profile_path, b"OLD_ENV=1\n").unwrap();
    let user_notes_path = workspace.path().join("user-notes.txt");
    fs::write(&user_notes_path, b"keep my notes\n").unwrap();

    let steps = vec![
        SetupStep::WriteFile {
            id: "write-config".into(),
            relative_path: PathBuf::from("config.toml"),
            content: b"mode = \"managed\"\n".to_vec(),
            executable: false,
            kind: ManagedKind::AmbiguousDotfile,
        },
        SetupStep::WriteFile {
            id: "write-profile".into(),
            relative_path: PathBuf::from("profile.env"),
            content: b"NEW_ENV=2\n".to_vec(),
            executable: false,
            kind: ManagedKind::AmbiguousDotfile,
        },
        SetupStep::WriteFile {
            id: "write-script".into(),
            relative_path: PathBuf::from("bin/check.sh"),
            content: b"#!/bin/sh\nexit 0\n".to_vec(),
            executable: true,
            kind: ManagedKind::ApprovedTool,
        },
        SetupStep::LocalTool {
            id: "install-fmt".into(),
            name: "fmt".into(),
            version: "1.2.0".into(),
            sha256: sha256_bytes(FMT_TOOL),
            content: FMT_TOOL.to_vec(),
        },
    ];

    let mut session = SetupSession::new("setup-rollback", TargetOs::Linux, workspace.path(), steps);
    let grants = SetupGrants::local_only();
    session.apply_all(&grants, &mut host).unwrap();

    let config_path = workspace.path().join("config.toml");
    fs::write(&config_path, b"mode = \"user-edited\"\n").unwrap();

    let base_versions = BTreeMap::from([("fmt".into(), "1.2.0".into())]);
    let base_spec = ReadinessSpec {
        required_paths: vec![
            PathBuf::from("config.toml"),
            PathBuf::from("profile.env"),
            PathBuf::from("bin/check.sh"),
            PathBuf::from(".orbist/tools/fmt-1.2.0"),
        ],
        expected_versions: vec![VersionExpectation {
            name: "fmt".into(),
            expected_version: "1.2.0".into(),
        }],
        permission_checks: vec![PermissionExpectation {
            relative_path: PathBuf::from("bin/check.sh"),
            require_executable: true,
        }],
        project_check_name: "cargo-check".into(),
    };

    let mut missing_path_spec = base_spec.clone();
    missing_path_spec
        .required_paths
        .push(PathBuf::from("missing/file.txt"));
    let mut verifier = StubVerifier::passing(base_versions.clone());
    let r1 = session.verify_readiness(&mut verifier, &missing_path_spec);
    assert!(!r1.ready);
    assert_ne!(session.state, SessionState::Ready);
    assert!(
        r1.failures
            .iter()
            .any(|f| matches!(f, ReadinessFailure::MissingOrEscapingPath(_)))
    );

    let mut bad_ver = StubVerifier::passing(BTreeMap::from([("fmt".into(), "0.9.0".into())]));
    let r2 = session.verify_readiness(&mut bad_ver, &base_spec);
    assert!(!r2.ready);
    assert_ne!(session.state, SessionState::Ready);
    assert!(
        r2.failures
            .iter()
            .any(|f| matches!(f, ReadinessFailure::VersionMismatch { .. }))
    );

    let mut bad_perm = StubVerifier::passing(base_versions.clone());
    bad_perm
        .deny_permission_for
        .insert(workspace.path().canonicalize().unwrap().join("bin/check.sh"));
    let r3 = session.verify_readiness(&mut bad_perm, &base_spec);
    assert!(!r3.ready);
    assert_ne!(session.state, SessionState::Ready);
    assert!(
        r3.failures
            .iter()
            .any(|f| matches!(f, ReadinessFailure::PermissionDenied { .. }))
    );

    let mut bad_check = StubVerifier::passing(base_versions);
    bad_check.project_check = Err("build failed".into());
    let r4 = session.verify_readiness(&mut bad_check, &base_spec);
    assert!(!r4.ready);
    assert_ne!(session.state, SessionState::Ready);
    assert!(
        r4.failures
            .iter()
            .any(|f| matches!(f, ReadinessFailure::ProjectCheckFailed { .. }))
    );

    let report = session.rollback().unwrap();
    assert_ne!(session.state, SessionState::Ready);
    assert!(
        report.outcomes.iter().any(|o| matches!(
            o,
            RollbackOutcome::Conflict { relative_path, .. } if relative_path == Path::new("config.toml")
        ))
    );
    assert!(
        report.outcomes.iter().any(|o| matches!(
            o,
            RollbackOutcome::Reverted { relative_path } if relative_path == Path::new("profile.env")
        ))
    );
    assert!(
        report.outcomes.iter().any(|o| matches!(
            o,
            RollbackOutcome::Reverted { relative_path } if relative_path == Path::new("bin/check.sh")
        ))
    );
    assert!(
        report.outcomes.iter().any(|o| matches!(
            o,
            RollbackOutcome::Reverted { relative_path } if relative_path == Path::new(".orbist/tools/fmt-1.2.0")
        ))
    );

    assert_eq!(fs::read(&config_path).unwrap(), b"mode = \"user-edited\"\n");
    assert_eq!(fs::read(&profile_path).unwrap(), b"OLD_ENV=1\n");
    assert!(!workspace.path().join("bin/check.sh").exists());
    assert!(!workspace.path().join(".orbist/tools/fmt-1.2.0").exists());
    assert_eq!(fs::read(&user_notes_path).unwrap(), b"keep my notes\n");

    let drift_ws = TempDir::new().unwrap();
    let tool_rel = PathBuf::from(".orbist/tools/fmt-1.2.0");
    let dot_rel = PathBuf::from(".envrc");
    fs::create_dir_all(drift_ws.path().join(".orbist/tools")).unwrap();
    fs::write(drift_ws.path().join(&tool_rel), b"tampered").unwrap();
    fs::write(drift_ws.path().join(&dot_rel), b"export USER_EDIT=1\n").unwrap();

    let entries = vec![
        DriftEntry {
            step_id: "install-fmt".into(),
            relative_path: tool_rel.clone(),
            kind: ManagedKind::ApprovedTool,
            expected_digest: sha256_bytes(FMT_TOOL),
            expected_content: FMT_TOOL.to_vec(),
            executable: true,
        },
        DriftEntry {
            step_id: "write-envrc".into(),
            relative_path: dot_rel.clone(),
            kind: ManagedKind::AmbiguousDotfile,
            expected_digest: sha256_bytes(b"export MANAGED=1\n"),
            expected_content: b"export MANAGED=1\n".to_vec(),
            executable: false,
        },
    ];

    let enabled = DriftPolicy { enabled: true };
    let first = reconcile_drift(drift_ws.path(), &entries, &enabled).unwrap();
    assert!(matches!(first[0], DriftOutcome::Repaired { .. }));
    assert!(matches!(first[1], DriftOutcome::NeedsReview { .. }));
    assert_eq!(fs::read(drift_ws.path().join(&tool_rel)).unwrap(), FMT_TOOL);
    assert_eq!(
        fs::read(drift_ws.path().join(&dot_rel)).unwrap(),
        b"export USER_EDIT=1\n"
    );

    let second = reconcile_drift(drift_ws.path(), &entries, &enabled).unwrap();
    assert!(matches!(second[0], DriftOutcome::Unchanged { .. }));
    assert!(matches!(second[1], DriftOutcome::NeedsReview { .. }));

    fs::write(drift_ws.path().join(&tool_rel), b"drifted-again").unwrap();
    let disabled = DriftPolicy { enabled: false };
    let stopped = reconcile_drift(drift_ws.path(), &entries, &disabled).unwrap();
    assert!(matches!(stopped[0], DriftOutcome::Disabled { .. }));
    assert_eq!(
        fs::read(drift_ws.path().join(&tool_rel)).unwrap(),
        b"drifted-again"
    );
}
