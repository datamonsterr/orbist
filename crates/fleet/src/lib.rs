mod coordinator;
mod device;
mod session;

pub use coordinator::{Assignment, Coordinator, Liveness, MemberStatus, Session, SessionRejection};
pub use device::Device;
pub use session::{SessionError, exchange, serve};

const CAPABILITIES: &[&str] = &["assignment", "heartbeat", "reconcile"];
