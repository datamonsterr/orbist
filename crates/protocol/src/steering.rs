use orbist_domain::tasks::TaskId;
use serde::{Deserialize, Serialize};

pub const STEERING: &str = "steering";
pub const QUOTA_READER: &str = "quota-reader";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Steering {
    pub task: TaskId,
    pub sequence: u64,
    pub generation: u64,
    pub text: String,
}
