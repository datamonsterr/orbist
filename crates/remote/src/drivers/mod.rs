pub mod version_cache;

use ring::digest::{SHA256, digest};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub worktree_path: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ExecutionLocation {
    Local,
    Cloud,
}

#[derive(Clone, Debug, Serialize)]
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

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStamp {
    #[serde(flatten)]
    applied: AppliedRuntime,
    auth_label: Option<String>,
    thread_id: String,
    native_session_ref: Option<String>,
    stamped_at: String,
}

impl RuntimeStamp {
    pub fn capture(
        mut applied: AppliedRuntime,
        account: Option<&str>,
        thread_id: String,
        native_session_ref: Option<String>,
        stamped_at: String,
    ) -> Self {
        for field in [&mut applied.cli_version, &mut applied.display_name] {
            *field = field
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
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

    pub fn applied(&self) -> &AppliedRuntime {
        &self.applied
    }

    pub fn auth_label(&self) -> Option<&str> {
        self.auth_label.as_deref()
    }

    pub fn format_runtime_short(&self) -> String {
        let run = &self.applied;
        let name = run.display_name.as_ref().unwrap_or(&run.driver);
        let version = run.cli_version.as_deref().unwrap_or("version unknown");
        format!("{name} {version} · {}", run.model)
    }
}

#[cfg(test)]
mod tests;
