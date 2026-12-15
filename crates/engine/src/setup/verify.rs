use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::ensure_inside_workspace;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionExpectation {
    pub name: String,
    pub expected_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionExpectation {
    pub relative_path: PathBuf,
    pub require_executable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadinessSpec {
    pub required_paths: Vec<PathBuf>,
    pub expected_versions: Vec<VersionExpectation>,
    pub permission_checks: Vec<PermissionExpectation>,
    pub project_check_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessFailure {
    MissingOrEscapingPath(PathBuf),
    VersionMismatch {
        name: String,
        expected: String,
        actual: Option<String>,
    },
    PermissionDenied {
        path: PathBuf,
        require_executable: bool,
    },
    ProjectCheckFailed {
        check: String,
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadinessReport {
    pub ready: bool,
    pub failures: Vec<ReadinessFailure>,
}

pub trait ReadinessVerifier {
    fn tool_version(&self, name: &str) -> Option<String>;
    fn check_permissions(&self, path: &Path, require_executable: bool) -> bool;
    fn run_project_check(&mut self, name: &str) -> Result<(), String>;
}

pub struct FsReadinessVerifier {
    pub versions: BTreeMap<String, String>,
    pub project_check: Result<(), String>,
}

impl ReadinessVerifier for FsReadinessVerifier {
    fn tool_version(&self, name: &str) -> Option<String> {
        self.versions.get(name).cloned()
    }

    fn check_permissions(&self, path: &Path, require_executable: bool) -> bool {
        let Ok(metadata) = fs::symlink_metadata(path) else {
            return false;
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            if require_executable {
                return metadata.permissions().mode() & 0o111 != 0;
            }
        }
        let _ = require_executable;
        true
    }

    fn run_project_check(&mut self, _name: &str) -> Result<(), String> {
        self.project_check.clone()
    }
}

pub(crate) fn evaluate_readiness(
    workspace: &Path,
    verifier: &mut impl ReadinessVerifier,
    spec: &ReadinessSpec,
) -> ReadinessReport {
    let mut failures = Vec::new();

    for relative in &spec.required_paths {
        match ensure_inside_workspace(workspace, relative) {
            Ok(path)
                if fs::symlink_metadata(&path).is_ok_and(|meta| !meta.file_type().is_symlink()) => {
            }
            _ => failures.push(ReadinessFailure::MissingOrEscapingPath(relative.clone())),
        }
    }

    for expected in &spec.expected_versions {
        let actual = verifier.tool_version(&expected.name);
        if actual.as_deref() != Some(expected.expected_version.as_str()) {
            failures.push(ReadinessFailure::VersionMismatch {
                name: expected.name.clone(),
                expected: expected.expected_version.clone(),
                actual,
            });
        }
    }

    for perm in &spec.permission_checks {
        match ensure_inside_workspace(workspace, &perm.relative_path) {
            Ok(path) if verifier.check_permissions(&path, perm.require_executable) => {}
            _ => failures.push(ReadinessFailure::PermissionDenied {
                path: perm.relative_path.clone(),
                require_executable: perm.require_executable,
            }),
        }
    }

    if let Err(detail) = verifier.run_project_check(&spec.project_check_name) {
        failures.push(ReadinessFailure::ProjectCheckFailed {
            check: spec.project_check_name.clone(),
            detail,
        });
    }

    ReadinessReport {
        ready: failures.is_empty(),
        failures,
    }
}
