#![allow(clippy::unwrap_used, clippy::panic, clippy::too_many_lines)]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use orbist_engine::inventory::host::{Host, Linux, MacOs, Windows};
use orbist_engine::setup::{
    BindingPolicy, ConsentKind, DriftEntry, DriftOutcome, DriftPolicy, HoldReason,
    HostPackageManager, LayerSource, LayerSpec, ManagedKind, PermissionExpectation,
    PlatformSubstitution, ReadinessFailure, ReadinessSpec, ReadinessVerifier, RollbackOutcome,
    SessionState, SetupError, SetupGrants, SetupSession, SetupStep, StepScope, StepStatus,
    TargetOs, ToolSpec, VersionExpectation, reconcile_drift, resolve_template, sha256_bytes,
};
use orbist_policy::Permission;
use tempfile::TempDir;

#[path = "support/recorded.rs"]
mod recorded;
use recorded::Recorded;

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
    template
        .permissions
        .insert("system_install".into(), Permission::Allow);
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
    project
        .permissions
        .insert("system_install".into(), Permission::Allow);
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
        if let Some(native) = expected_pkg {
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
        } else {
            assert_eq!(pkg.native_name, None);
            assert!(matches!(
                pkg.held,
                Some(HoldReason::UnsupportedPlatform {
                    os: TargetOs::Windows,
                    ..
                })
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
    assert_eq!(
        host.calls,
        [] as [(std::string::String, std::string::String); 0]
    );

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
    bad_perm.deny_permission_for.insert(
        workspace
            .path()
            .canonicalize()
            .unwrap()
            .join("bin/check.sh"),
    );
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
    assert!(report.outcomes.iter().any(|o| matches!(
        o,
        RollbackOutcome::Conflict { relative_path, .. } if relative_path == Path::new("config.toml")
    )));
    assert!(report.outcomes.iter().any(|o| matches!(
        o,
        RollbackOutcome::Reverted { relative_path } if relative_path == Path::new("profile.env")
    )));
    assert!(report.outcomes.iter().any(|o| matches!(
        o,
        RollbackOutcome::Reverted { relative_path } if relative_path == Path::new("bin/check.sh")
    )));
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
use std::process::Command;

use orbist_engine::inventory::{
    CommitOutcome, ConsentId, DeviceId, GitInventory, InventoryChange, InventoryError,
    InventoryMemory, ItemId, MachineAdapter, MachineScanner, Platform, PushOptIn, RawChange,
    RawPackage, RawResources, RemoteDestination, RemoteKind, SanitizedValue, ScanConsent, ScanMode,
    Scope, SimulatedAdapter, VaultCatalog,
};
use secrecy::SecretString;

type Test = Result<(), Box<dyn std::error::Error>>;

fn run_git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Orbist Test")
        .env("GIT_AUTHOR_EMAIL", "test@orbist.local")
        .env("GIT_COMMITTER_NAME", "Orbist Test")
        .env("GIT_COMMITTER_EMAIL", "test@orbist.local")
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn fixture_adapter(platform: Platform) -> SimulatedAdapter {
    let manager = match platform {
        Platform::MacOs => "homebrew",
        Platform::Linux => "apt",
        Platform::Windows => "winget",
    };
    let os_name = match platform {
        Platform::MacOs => "macos",
        Platform::Linux => "linux",
        Platform::Windows => "windows",
    };
    let mut variables = BTreeMap::new();
    variables.insert("EDITOR".to_owned(), "nvim".to_owned());
    variables.insert("LANG".to_owned(), "en_US.UTF-8".to_owned());

    let mut dotfiles = BTreeMap::new();
    dotfiles.insert(
        ".gitconfig".to_owned(),
        "[user]\nname = Ada Lovelace\n[init]\ndefaultBranch = main\n".to_owned(),
    );

    let packages = vec![
        RawPackage {
            manager: manager.to_owned(),
            name: "ripgrep".to_owned(),
            version: "14.1.0".to_owned(),
        },
        RawPackage {
            manager: manager.to_owned(),
            name: "git".to_owned(),
            version: "2.47.0".to_owned(),
        },
    ];

    let resources = RawResources {
        os: os_name.to_owned(),
        arch: "x86_64".to_owned(),
        cpu_cores: 8,
        memory_mb: 16384,
        disk_free_mb: 120_000,
    };

    SimulatedAdapter::new(platform, variables, dotfiles, packages, resources)
}

#[test]
fn scan_consent() -> Test {
    type Build = fn(&Recorded) -> Box<dyn MachineAdapter + '_>;
    let platforms: [(Platform, Recorded, Build, &str); 3] = [
        (
            Platform::MacOs,
            Recorded::macos(),
            |s| Box::new(Host::new(MacOs, s)),
            "system_profiler",
        ),
        (
            Platform::Linux,
            Recorded::linux(),
            |s| Box::new(Host::new(Linux, s)),
            "/var/lib/dpkg/status",
        ),
        (
            Platform::Windows,
            Recorded::windows(),
            |s| Box::new(Host::new(Windows, s)),
            "reg query",
        ),
    ];
    for (platform, source, build, probe) in &platforms {
        let mut adapter = build(source);
        assert_eq!(adapter.platform(), *platform);
        let device = DeviceId::new(format!("dev-{platform:?}").to_lowercase())?;
        let mut scanner = MachineScanner::new(device.clone(), VaultCatalog::default());

        assert_eq!(
            scanner.scan_once(&mut *adapter),
            Err(InventoryError::ConsentRequired)
        );
        assert_eq!(source.reads(), 0);
        assert!(!scanner.is_watching());

        let mut partial_scopes = BTreeSet::new();
        partial_scopes.insert(Scope::Packages);
        scanner.set_consent(ScanConsent::new(
            ConsentId::new("consent-manual")?,
            device.clone(),
            ScanMode::Once,
            partial_scopes,
        ));
        let manual_partial = scanner.scan_once(&mut *adapter)?;
        assert!(!manual_partial.upserted.is_empty());
        assert!(source.touched(probe));
        assert!(!source.touched("/proc/meminfo"));
        assert!(!source.touched("SPHardwareDataType"));
        assert!(!source.touched("powershell"));
        assert!(!source.touched("run df"));

        let all_scopes = Scope::ALL.into_iter().collect::<BTreeSet<_>>();
        scanner.set_consent(ScanConsent::new(
            ConsentId::new("consent-continuous")?,
            device.clone(),
            ScanMode::Continuous,
            all_scopes.clone(),
        ));
        let baseline = scanner.start_continuous(&mut *adapter)?;
        assert!(scanner.is_watching());

        let mut continuous_memory = InventoryMemory::new(device.clone());
        continuous_memory.apply_delta(&baseline)?;

        match platform {
            Platform::Linux => {
                let mut status = recorded::fixture("linux/dpkg-status");
                status.push_str("Package: ripgrep\nStatus: install ok installed\nVersion: 14.1.1\n\n");
                source.replace_file("/var/lib/dpkg/status", status);
            }
            Platform::MacOs => source.replace_command(
                "system_profiler SPApplicationsDataType",
                recorded::fixture("macos/applications.json").replace(
                    "\"Helper\"",
                    "\"Ripgrep\", \"version\" : \"14.1.1\" }, { \"_name\" : \"Helper\"",
                ),
            ),
            Platform::Windows => source.replace_command(
                "reg /s",
                recorded::fixture("windows/uninstall.txt")
                    + "HKEY_LOCAL_MACHINE\\Software\\Uninstall\\Rg\n    DisplayName    REG_SZ    Ripgrep\n    DisplayVersion    REG_SZ    14.1.1\n",
            ),
        }
        let incremental = scanner
            .poll_incremental(&mut *adapter)?
            .ok_or("expected incremental delta after package update")?;
        continuous_memory.apply_delta(&incremental)?;

        let mut manual_scanner = MachineScanner::new(device.clone(), VaultCatalog::default());
        manual_scanner.set_consent(ScanConsent::new(
            ConsentId::new("consent-verify")?,
            device.clone(),
            ScanMode::Once,
            all_scopes,
        ));
        let manual_full = manual_scanner.scan_once(&mut *adapter)?;
        let mut manual_memory = InventoryMemory::new(device);
        manual_memory.apply_delta(&manual_full)?;

        let continuous_values: BTreeMap<_, _> = continuous_memory
            .inspect()
            .items
            .into_iter()
            .map(|(k, v)| (k, v.value))
            .collect();
        let manual_values: BTreeMap<_, _> = manual_memory
            .inspect()
            .items
            .into_iter()
            .map(|(k, v)| (k, v.value))
            .collect();
        assert_eq!(continuous_values, manual_values);
        assert!(
            manual_values
                .values()
                .any(|v| format!("{v:?}").contains("14.1.1"))
        );
    }
    Ok(())
}

#[test]
fn stop_scan() -> Test {
    let dir = TempDir::new()?;
    let repo = GitInventory::init_local(dir.path(), "inventory")?;
    let device = DeviceId::new("dev-stop")?;
    let mut adapter = fixture_adapter(Platform::Linux);
    let mut scanner = MachineScanner::new(device.clone(), VaultCatalog::default());
    let scopes = Scope::ALL.into_iter().collect::<BTreeSet<_>>();

    scanner.set_consent(ScanConsent::new(
        ConsentId::new("consent-watch")?,
        device.clone(),
        ScanMode::Continuous,
        scopes,
    ));
    let baseline = scanner.start_continuous(&mut adapter)?;
    let mut memory = InventoryMemory::new(device.clone());
    memory.apply_delta(&baseline)?;
    let base_commit = match repo.commit_view(&memory.inspect(), None, "baseline inventory")? {
        CommitOutcome::Committed(id) => id,
        CommitOutcome::Unchanged(_) => return Err("expected initial commit".into()),
    };

    adapter.queue_change(RawChange::DotfileUpdated {
        path: ".gitconfig".to_owned(),
        content: "[user]\nname = Pending Change\n".to_owned(),
    });
    let staged = scanner.stage_incremental(&mut adapter)?;
    assert!(staged > 0);
    assert!(scanner.pending_count() > 0);

    let reads_before_withdraw = adapter.total_reads();
    let discarded = scanner.withdraw_consent();
    assert!(discarded > 0);
    assert_eq!(scanner.pending_count(), 0);
    assert!(!scanner.is_watching());

    adapter.set_dotfile(
        ".gitconfig".to_owned(),
        "[user]\nname = Post Withdraw Mutation\n".to_owned(),
    );
    adapter.queue_change(RawChange::PackageUpdated(RawPackage {
        manager: "apt".to_owned(),
        name: "fd".to_owned(),
        version: "9.0.0".to_owned(),
    }));

    assert_eq!(
        scanner.poll_incremental(&mut adapter),
        Err(InventoryError::ConsentRequired)
    );
    assert_eq!(
        scanner.flush_pending(),
        Err(InventoryError::ConsentRequired)
    );
    assert_eq!(
        scanner.scan_once(&mut adapter),
        Err(InventoryError::ConsentRequired)
    );
    assert_eq!(adapter.total_reads(), reads_before_withdraw);
    assert_eq!(repo.head_commit()?, Some(base_commit));
    Ok(())
}

#[test]
fn sanitized_history() -> Test {
    let dir = TempDir::new()?;
    let repo = GitInventory::init_local(dir.path(), "inventory")?;
    let device = DeviceId::new("dev-sanitized")?;

    let planted_direct = "sk-live-canary-99112233";
    let planted_nested = "ghp_nestedCanarySecret1234567890";
    let planted_url_pass = "s3cr3tUrlP4ssw0rd";
    let planted_multiline = "-----BEGIN OPENSSH PRIVATE KEY-----\nMIIEpAIBAAKCAQEAcanarykeyline1\nMIIEpAIBAAKCAQEAcanarykeyline2\n-----END OPENSSH PRIVATE KEY-----";
    let planted_b64_raw = "token=canary-base64-secret-value";
    let planted_b64 = "dG9rZW49Y2FuYXJ5LWJhc2U2NC1zZWNyZXQtdmFsdWU=";
    let planted_hex = "70617373776f72643d63616e6172792d686578";
    let planted_pct = "https%3A%2F%2Fadmin%3As3cr3tUrlP4ssw0rd%40git.internal%2Frepo.git";

    let mut vault = VaultCatalog::default();
    vault.register(
        "vault://github/pat",
        SecretString::from(planted_nested.to_owned()),
    );
    vault.register(
        "vault://openai/key",
        SecretString::from(planted_direct.to_owned()),
    );

    let mut variables = BTreeMap::new();
    variables.insert("EDITOR".to_owned(), "nvim".to_owned());
    variables.insert("VISUAL".to_owned(), "/home/private-user/editor".to_owned());
    variables.insert("OPENAI_API_KEY".to_owned(), planted_direct.to_owned());
    variables.insert("GITHUB_TOKEN".to_owned(), planted_nested.to_owned());
    variables.insert("UNLISTED_CUSTOM".to_owned(), "should-not-appear".to_owned());
    variables.insert(
        "CARGO_HOME".to_owned(),
        format!("https://bot:{planted_url_pass}@proxy.internal/cargo"),
    );
    variables.insert("LANG".to_owned(), planted_b64.to_owned());
    variables.insert("TZ".to_owned(), planted_hex.to_owned());
    variables.insert("TERM".to_owned(), planted_pct.to_owned());

    let mut dotfiles = BTreeMap::new();
    dotfiles.insert(
        ".gitconfig".to_owned(),
        format!(
            "[user]\nname = Grace Hopper\n[init]\ndefaultBranch = main\n[url \"https://user:{planted_url_pass}@github.com/\"]\ninsteadOf = git@github.com:\n[credential]\nhelper = store\n"
        ),
    );
    dotfiles.insert("/home/private-user/script".to_owned(), "bad".to_owned());
    dotfiles.insert(
        "settings.json".to_owned(),
        serde_json::json!({
            "theme": "quiet","unknown":"opaque-fake-credential","editor":"/home/private-user/bin",
            "nested": {
                "token": planted_nested,
                "pem": planted_multiline,
                "b64": planted_b64,
                "safe": "enabled"
            }
        })
        .to_string(),
    );
    dotfiles.insert(
        "ambiguous.sh".to_owned(),
        "if [ -f ~/.local ]; then eval \"$RANDOM_STUFF\"; fi\n".to_owned(),
    );
    dotfiles.insert(
        ".zsh_history".to_owned(),
        format!(": 1700000000:0;export TOKEN={planted_direct}\n"),
    );

    let packages = vec![RawPackage {
        manager: "apt".to_owned(),
        name: "git".to_owned(),
        version: "2.47.0".to_owned(),
    }];
    let resources = RawResources {
        os: "linux".to_owned(),
        arch: "x86_64".to_owned(),
        cpu_cores: 4,
        memory_mb: 8192,
        disk_free_mb: 64000,
    };

    let mut adapter =
        SimulatedAdapter::new(Platform::Linux, variables, dotfiles, packages, resources);
    let mut scanner = MachineScanner::new(device.clone(), vault.clone());
    scanner.set_consent(ScanConsent::new(
        ConsentId::new("consent-sanitize")?,
        device.clone(),
        ScanMode::Once,
        Scope::ALL.into_iter().collect(),
    ));

    let delta = scanner.scan_once(&mut adapter)?;
    let mut memory = InventoryMemory::new(device.clone());
    memory.apply_delta(&delta)?;
    let view = memory.inspect();

    assert_eq!(
        view.items
            .get(&ItemId::new(Scope::Variables, "EDITOR"))
            .map(|i| &i.value),
        Some(&SanitizedValue::Text("nvim".to_owned()))
    );
    assert_eq!(
        view.items
            .get(&ItemId::new(Scope::Variables, "OPENAI_API_KEY"))
            .map(|i| &i.value),
        Some(&SanitizedValue::VaultRef("vault://openai/key".to_owned()))
    );
    assert_eq!(
        view.items
            .get(&ItemId::new(Scope::Variables, "GITHUB_TOKEN"))
            .map(|i| &i.value),
        Some(&SanitizedValue::VaultRef("vault://github/pat".to_owned()))
    );
    assert!(
        !view
            .items
            .contains_key(&ItemId::new(Scope::Variables, "UNLISTED_CUSTOM"))
    );
    assert!(
        !view
            .items
            .contains_key(&ItemId::new(Scope::Variables, "CARGO_HOME"))
    );
    assert!(
        !view
            .items
            .contains_key(&ItemId::new(Scope::Dotfiles, "ambiguous.sh"))
    );
    assert!(
        !view
            .items
            .contains_key(&ItemId::new(Scope::Dotfiles, ".zsh_history"))
    );
    assert!(view.omitted.iter().any(|entry| entry.key == "ambiguous.sh"));
    assert!(view.omitted.iter().any(|entry| entry.key == ".zsh_history"));

    let outcome = repo.commit_view_with_vault(
        &view,
        &vault,
        None,
        &format!("inventory sync {planted_direct}"),
    )?;
    assert!(matches!(outcome, CommitOutcome::Committed(_)));

    let all_objects = run_git(dir.path(), &["rev-list", "--all", "--objects"])?;
    let mut corpus = run_git(dir.path(), &["log", "--all", "--format=%B"])?;
    for line in all_objects.lines() {
        if let Some(oid) = line.split_whitespace().next() {
            let content = run_git(dir.path(), &["cat-file", "-p", oid])?;
            corpus.push('\n');
            corpus.push_str(&content);
        }
    }

    for secret in [
        planted_direct,
        planted_nested,
        planted_url_pass,
        "BEGIN OPENSSH PRIVATE KEY",
        "canarykeyline1",
        planted_b64,
        planted_b64_raw,
        planted_hex,
        "canary-hex",
        planted_pct,
        "should-not-appear",
        "opaque-fake-credential",
        "private-user",
    ] {
        assert!(
            !corpus.contains(secret),
            "leaked forbidden content {secret} in git objects or messages"
        );
    }
    assert!(corpus.contains("vault://github/pat"));
    assert!(corpus.contains("vault://openai/key"));
    Ok(())
}

#[test]
fn preserve_repository() -> Test {
    let dir = TempDir::new()?;
    run_git(dir.path(), &["init", "-b", "main"])?;
    std::fs::write(dir.path().join("README.md"), "# Agent Home\n")?;
    std::fs::create_dir_all(dir.path().join("skills"))?;
    std::fs::write(dir.path().join("skills/notes.md"), "existing convention\n")?;
    run_git(dir.path(), &["add", "."])?;
    run_git(dir.path(), &["commit", "-m", "initial agent home"])?;
    let initial_head = run_git(dir.path(), &["rev-parse", "HEAD"])?;

    std::fs::write(dir.path().join("staged_unrelated.txt"), "staged work\n")?;
    run_git(dir.path(), &["add", "staged_unrelated.txt"])?;
    std::fs::write(
        dir.path().join("README.md"),
        "# Agent Home\nunstaged user edit\n",
    )?;

    let repo = GitInventory::open_existing(dir.path(), "machines")?;
    let device = DeviceId::new("workstation-1")?;
    let mut adapter = fixture_adapter(Platform::MacOs);
    let mut scanner = MachineScanner::new(device.clone(), VaultCatalog::default());
    scanner.set_consent(ScanConsent::new(
        ConsentId::new("consent-repo")?,
        device.clone(),
        ScanMode::Once,
        Scope::ALL.into_iter().collect(),
    ));
    let delta = scanner.scan_once(&mut adapter)?;
    let mut memory = InventoryMemory::new(device);
    memory.apply_delta(&delta)?;

    let first_commit = match repo.commit_view(
        &memory.inspect(),
        Some(initial_head.as_str()),
        "update sanitized inventory",
    )? {
        CommitOutcome::Committed(id) => id,
        CommitOutcome::Unchanged(_) => return Err("expected first scoped commit".into()),
    };

    let commit_count: usize = run_git(dir.path(), &["rev-list", "--count", "HEAD"])?.parse()?;
    assert_eq!(commit_count, 2);

    let changed_in_commit = run_git(
        dir.path(),
        &[
            "diff-tree",
            "--no-commit-id",
            "--name-only",
            "-r",
            first_commit.as_str(),
        ],
    )?;
    assert_eq!(changed_in_commit, "machines/workstation-1.json");

    let cached_diff = run_git(dir.path(), &["diff", "--cached", "--name-status"])?;
    assert_eq!(cached_diff, "A\tstaged_unrelated.txt");

    let unstaged_diff = run_git(dir.path(), &["diff", "--name-status"])?;
    assert_eq!(unstaged_diff, "M\tREADME.md");

    assert_eq!(
        std::fs::read_to_string(dir.path().join("skills/notes.md"))?,
        "existing convention\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("README.md"))?,
        "# Agent Home\nunstaged user edit\n"
    );

    let rescan_delta = scanner.scan_once(&mut adapter)?;
    memory.apply_delta(&rescan_delta)?;
    let second_outcome = repo.commit_view(
        &memory.inspect(),
        Some(first_commit.as_str()),
        "rescan unchanged",
    )?;
    assert_eq!(second_outcome, CommitOutcome::Unchanged(first_commit));
    let commit_count_after: usize =
        run_git(dir.path(), &["rev-list", "--count", "HEAD"])?.parse()?;
    assert_eq!(commit_count_after, 2);
    Ok(())
}

#[test]
fn push_consent() -> Test {
    let local_dir = TempDir::new()?;
    let private_gh_remote = TempDir::new()?;
    let switched_remote = TempDir::new()?;
    let peer_clone = TempDir::new()?;

    run_git(private_gh_remote.path(), &["init", "--bare", "-b", "main"])?;
    run_git(switched_remote.path(), &["init", "--bare", "-b", "main"])?;

    let repo = GitInventory::init_local(local_dir.path(), "inventory")?;
    let gh_url = private_gh_remote.path().to_string_lossy().into_owned();
    let switched_url = switched_remote.path().to_string_lossy().into_owned();
    run_git(local_dir.path(), &["remote", "add", "origin", &gh_url])?;

    let device = DeviceId::new("dev-push")?;
    let mut adapter = fixture_adapter(Platform::Linux);
    let mut scanner = MachineScanner::new(device.clone(), VaultCatalog::default());
    scanner.set_consent(ScanConsent::new(
        ConsentId::new("consent-push-scan")?,
        device.clone(),
        ScanMode::Once,
        Scope::ALL.into_iter().collect(),
    ));
    let delta = scanner.scan_once(&mut adapter)?;
    let mut memory = InventoryMemory::new(device);
    memory.apply_delta(&delta)?;

    let head = match repo.commit_view(&memory.inspect(), None, "initial sanitized inventory")? {
        CommitOutcome::Committed(id) => id,
        CommitOutcome::Unchanged(_) => return Err("expected initial commit".into()),
    };

    assert!(
        run_git(private_gh_remote.path(), &["rev-list", "--all"])?.is_empty(),
        "commit must not implicitly push"
    );

    let destination = RemoteDestination {
        name: "origin".to_owned(),
        url: gh_url.clone(),
        branch: "main".to_owned(),
        kind: RemoteKind::PrivateGitHub,
        is_private: true,
    };
    let review = repo.review_outgoing(&destination, &VaultCatalog::default())?;
    assert_eq!(review.head, head);
    assert_eq!(review.commits.len(), 1);

    let denied_opt_in = PushOptIn {
        destination: destination.clone(),
        reviewed_head: head.clone(),
        approved: false,
    };
    assert_eq!(
        repo.push_guarded(&denied_opt_in, &VaultCatalog::default()),
        Err(InventoryError::PushDenied)
    );
    assert_eq!(
        run_git(private_gh_remote.path(), &["rev-list", "--all"])?,
        ""
    );

    let approved_opt_in = PushOptIn {
        destination: destination.clone(),
        reviewed_head: head.clone(),
        approved: true,
    };
    run_git(
        local_dir.path(),
        &["remote", "set-url", "--push", "origin", &switched_url],
    )?;
    assert!(matches!(
        repo.push_guarded(&approved_opt_in, &VaultCatalog::default()),
        Err(InventoryError::RemoteChanged { .. })
    ));
    run_git(
        local_dir.path(),
        &["config", "--unset", "remote.origin.pushurl"],
    )?;
    run_git(
        local_dir.path(),
        &["remote", "set-url", "origin", &switched_url],
    )?;
    assert!(matches!(
        repo.push_guarded(&approved_opt_in, &VaultCatalog::default()),
        Err(InventoryError::RemoteChanged { .. })
    ));
    assert_eq!(run_git(switched_remote.path(), &["rev-list", "--all"])?, "");
    assert_eq!(repo.head_commit()?, Some(head.clone()));

    let reauthorized_destination = RemoteDestination {
        name: "origin".to_owned(),
        url: switched_url.clone(),
        branch: "main".to_owned(),
        kind: RemoteKind::ExistingPrivate,
        is_private: true,
    };
    let reauthorized_opt_in = PushOptIn {
        destination: reauthorized_destination.clone(),
        reviewed_head: head.clone(),
        approved: true,
    };
    repo.push_guarded(&reauthorized_opt_in, &VaultCatalog::default())?;
    assert_eq!(
        run_git(switched_remote.path(), &["rev-parse", "refs/heads/main"])?,
        head.as_str()
    );

    run_git(peer_clone.path(), &["clone", &switched_url, "."])?;
    std::fs::write(peer_clone.path().join("other.txt"), "divergent peer\n")?;
    run_git(peer_clone.path(), &["add", "other.txt"])?;
    run_git(peer_clone.path(), &["commit", "-m", "remote divergence"])?;
    run_git(peer_clone.path(), &["push", "origin", "main"])?;
    let remote_head = run_git(switched_remote.path(), &["rev-parse", "refs/heads/main"])?;

    adapter.set_package(RawPackage {
        manager: "apt".to_owned(),
        name: "ripgrep".to_owned(),
        version: "14.2.0".to_owned(),
    });
    let next_delta = scanner.scan_once(&mut adapter)?;
    memory.apply_delta(&next_delta)?;
    let local_next = match repo.commit_view(
        &memory.inspect(),
        Some(head.as_str()),
        "local package update",
    )? {
        CommitOutcome::Committed(id) => id,
        CommitOutcome::Unchanged(_) => return Err("expected second local commit".into()),
    };

    let next_opt_in = PushOptIn {
        destination: reauthorized_destination,
        reviewed_head: local_next.clone(),
        approved: true,
    };
    assert_eq!(
        repo.push_guarded(&next_opt_in, &VaultCatalog::default()),
        Err(InventoryError::NonFastForward)
    );
    assert_eq!(repo.head_commit()?, Some(local_next));
    assert_eq!(
        run_git(switched_remote.path(), &["rev-parse", "refs/heads/main"])?,
        remote_head
    );
    Ok(())
}

#[test]
fn memory_inspect_correct_forget_tombstones() -> Test {
    let device = DeviceId::new("dev-memory")?;
    let mut adapter = fixture_adapter(Platform::MacOs);
    let mut scanner = MachineScanner::new(device.clone(), VaultCatalog::default());
    scanner.set_consent(ScanConsent::new(
        ConsentId::new("consent-mem")?,
        device.clone(),
        ScanMode::Once,
        Scope::ALL.into_iter().collect(),
    ));
    let delta = scanner.scan_once(&mut adapter)?;
    let mut memory = InventoryMemory::new(device);
    memory.apply_delta(&delta)?;
    memory.record_commit();

    let editor_id = ItemId::new(Scope::Variables, "EDITOR");
    memory.apply_change(InventoryChange::Correct(
        editor_id.clone(),
        SanitizedValue::Text("hx".to_owned()),
    ))?;
    assert_eq!(
        memory.inspect().items.get(&editor_id).map(|i| &i.value),
        Some(&SanitizedValue::Text("hx".to_owned()))
    );

    let pkg_id = ItemId::new(Scope::Packages, "homebrew:git");
    memory.apply_change(InventoryChange::Forget(pkg_id.clone()))?;
    let view = memory.inspect();
    assert!(!view.items.contains_key(&pkg_id));
    assert!(view.tombstones.contains_key(&pkg_id));
    assert!(view.retention.retained_commits > 0);
    assert_ne!(view.retention.explanation, "");

    let stale_rescan = scanner.scan_once(&mut adapter)?;
    memory.apply_delta(&stale_rescan)?;
    let after_rescan = memory.inspect();
    assert!(!after_rescan.items.contains_key(&pkg_id));
    assert_eq!(
        after_rescan.items.get(&editor_id).map(|i| &i.value),
        Some(&SanitizedValue::Text("hx".to_owned()))
    );

    let mut peer_memory = InventoryMemory::new(DeviceId::new("dev-memory")?);
    peer_memory.apply_delta(&delta)?;
    let tombstones: Vec<_> = after_rescan.tombstones.values().cloned().collect();
    let items: Vec<_> = after_rescan.items.values().cloned().collect();
    peer_memory.merge_remote(&items, &tombstones);
    assert!(!peer_memory.inspect().items.contains_key(&pkg_id));
    assert!(peer_memory.inspect().tombstones.contains_key(&pkg_id));
    assert_eq!(
        peer_memory
            .inspect()
            .items
            .get(&editor_id)
            .map(|i| &i.value),
        Some(&SanitizedValue::Text("hx".to_owned()))
    );
    Ok(())
}

#[test]
fn native_scoped_files() -> Test {
    use orbist_engine::inventory::{MachineAdapter, NativeMachine};
    let root = TempDir::new()?;
    std::fs::write(
        root.path().join(".gitconfig"),
        "[init]\ndefaultBranch = main",
    )?;
    let mut source = fixture_adapter(Platform::Linux);
    let mut native = NativeMachine::new(root.path(), &mut source);
    let device = DeviceId::new("target")?;
    let mut scanner = MachineScanner::new(device.clone(), VaultCatalog::default());
    assert!(scanner.scan_once(&mut native).is_err());
    scanner.set_consent(ScanConsent::new(
        ConsentId::new("files")?,
        device,
        ScanMode::Once,
        BTreeSet::from([Scope::Dotfiles]),
    ));
    let snapshot = scanner.scan_once(&mut native)?;
    assert_eq!(snapshot.platform, native.platform());
    assert!(
        snapshot
            .upserted
            .contains_key(&ItemId::new(Scope::Dotfiles, ".gitconfig"))
    );
    assert_eq!(source.total_reads(), 0);
    Ok(())
}

#[test]
fn reject_untrusted_correction() -> Test {
    let mut memory = InventoryMemory::new(DeviceId::new("work")?);
    for (id, value) in [
        (
            ItemId::new(Scope::Variables, "GITHUB_TOKEN"),
            SanitizedValue::Text("opaque-value".into()),
        ),
        (
            ItemId::new(Scope::Dotfiles, "settings.json"),
            SanitizedValue::Fields(BTreeMap::from([(
                "unknown".into(),
                SanitizedValue::Text("opaque-value".into()),
            )])),
        ),
        (
            ItemId::new(Scope::Variables, "EDITOR"),
            SanitizedValue::Text("C:\\Users\\private-user\\bin".into()),
        ),
    ] {
        assert!(
            memory
                .apply_change(InventoryChange::Correct(id, value))
                .is_err()
        );
    }
    assert!(memory.inspect().items.is_empty());
    Ok(())
}
