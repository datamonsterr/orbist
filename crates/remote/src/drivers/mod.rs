pub mod version_cache;

use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub worktree_path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExecutionLocation {
    Local,
    Cloud,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedRuntime {
    pub config_revision: u64,
    pub driver: String,
    pub instance_id: String,
    pub display_name: Option<String>,
    pub cli_version: Option<String>,
    pub model: String,
    pub model_options: serde_json::Map<String, serde_json::Value>,
    pub environment_id: String,
    pub machine_label: Option<String>,
    pub execution_location: ExecutionLocation,
    pub runtime_mode: String,
    pub workspace: Option<Workspace>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStamp {
    #[serde(flatten)]
    applied: AppliedRuntime,
    auth_label: Option<String>,
    thread_id: String,
    native_session_ref: Option<String>,
    stamped_at: String,
}

fn trim_non_empty(value: Option<&str>) -> Option<String> {
    orbist_trace::skip!(
        "trim_non_empty is an internal helper of the driver runtime stamp with no externally visible transition of its own"
    );
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl RuntimeStamp {
    #[must_use]
    pub fn capture(
        mut applied: AppliedRuntime,
        account: Option<&str>,
        thread_id: String,
        native_session_ref: Option<String>,
        stamped_at: String,
    ) -> Self {
        orbist_trace::skip!(
            "RuntimeStamp::capture is an internal helper of the driver runtime stamp with no externally visible transition of its own"
        );
        applied.cli_version = trim_non_empty(applied.cli_version.as_deref());
        applied.display_name = trim_non_empty(applied.display_name.as_deref());
        applied.machine_label = trim_non_empty(applied.machine_label.as_deref());
        applied.workspace = applied.workspace.and_then(|mut workspace| {
            workspace.repo = trim_non_empty(workspace.repo.as_deref());
            workspace.branch = trim_non_empty(workspace.branch.as_deref());
            workspace.worktree_path = trim_non_empty(workspace.worktree_path.as_deref());
            (workspace.repo.is_some()
                || workspace.branch.is_some()
                || workspace.worktree_path.is_some())
            .then_some(workspace)
        });
        let native_session_ref = native_session_ref.and_then(|value| trim_non_empty(Some(&value)));
        let auth_label = account.map(str::trim).filter(|s| !s.is_empty()).map(|id| {
            let hash = digest(&SHA256, id.as_bytes());
            let [a, b, c, d, ..] = *hash.as_ref() else {
                return "••••".to_owned();
            };
            format!("•••• {a:02x}{b:02x}{c:02x}{d:02x}")
        });
        Self {
            applied,
            auth_label,
            thread_id,
            native_session_ref,
            stamped_at,
        }
    }

    #[must_use]
    pub fn applied(&self) -> &AppliedRuntime {
        orbist_trace::skip!(
            "RuntimeStamp::applied is a read-only or arithmetic helper for the driver runtime stamp; its caller records any transition"
        );
        &self.applied
    }

    #[must_use]
    pub fn auth_label(&self) -> Option<&str> {
        orbist_trace::skip!(
            "RuntimeStamp::auth_label is an internal helper of the driver runtime stamp with no externally visible transition of its own"
        );
        self.auth_label.as_deref()
    }

    #[must_use]
    pub fn thread_id(&self) -> &str {
        orbist_trace::skip!(
            "RuntimeStamp::thread_id is an internal helper of the driver runtime stamp with no externally visible transition of its own"
        );
        &self.thread_id
    }

    #[must_use]
    pub fn native_session_ref(&self) -> Option<&str> {
        orbist_trace::skip!(
            "RuntimeStamp::native_session_ref is an internal helper of the driver runtime stamp with no externally visible transition of its own"
        );
        self.native_session_ref.as_deref()
    }

    #[must_use]
    pub fn stamped_at(&self) -> &str {
        orbist_trace::skip!(
            "RuntimeStamp::stamped_at is an internal helper of the driver runtime stamp with no externally visible transition of its own"
        );
        &self.stamped_at
    }

    #[must_use]
    pub fn format_runtime_short(&self) -> String {
        orbist_trace::skip!(
            "RuntimeStamp::format_runtime_short is a deterministic or low-level step of the driver runtime stamp and its owning caller records the resulting state change"
        );
        let run = &self.applied;
        let name = run.display_name.as_ref().unwrap_or(&run.driver);
        let version = run.cli_version.as_deref().unwrap_or("version unknown");
        format!("{name} {version} · {}", run.model)
    }
}

#[cfg(test)]
mod tests;
