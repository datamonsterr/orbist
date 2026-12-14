mod coordinator;
mod device;
mod persisted;
mod session;

pub use coordinator::{Assignment, Coordinator, CoordinatorError, Liveness, MemberStatus, Session};
pub use device::Device;
pub use session::{SessionError, exchange, serve};

const PROGRESS_STEPS: &str = "progress-steps";
const CAPABILITIES: &[&str] = &["assignment", "heartbeat", "reconcile", PROGRESS_STEPS];
