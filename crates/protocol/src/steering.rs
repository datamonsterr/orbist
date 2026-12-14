use orbist_domain::tasks::TaskId;
use serde::{Deserialize, Serialize};

pub const STEERING: &str = "steering";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Steering {
    pub task: TaskId,
    pub sequence: u64,
    pub generation: u64,
    pub text: String,
}
