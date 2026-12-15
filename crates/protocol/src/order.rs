use orbist_domain::{projects::NavigationTarget, tasks::AttemptRef};
use serde::{Deserialize, Serialize};

pub const PROJECT_GRANTS: &str = "project-grants";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskOrder {
    pub attempt: AttemptRef,
    pub target: NavigationTarget,
    pub instructions: Vec<String>,
    pub grants: Vec<String>,
}
