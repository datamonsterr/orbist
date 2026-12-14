mod checkpoint;
pub mod consensus;
mod coordinator;
mod device;
mod durable;
mod effects;
mod movement;
mod orders;
mod persisted;
mod replica;
mod session;

pub use checkpoint::{
    Captured, Checkpoint, CheckpointError, RECOVERY_TARGET, TurnEvidence, capture, restore,
};
pub use consensus::{Fence, FenceReceipt, Takeover, Topology};
pub use coordinator::{Assignment, Coordinator, CoordinatorError, Liveness, MemberStatus, Session};
pub use device::Device;
pub use durable::{Durable, Replicated};
pub use effects::{EffectError, ExternalService, perform};
pub use movement::{HomeMove, MoveError, MoveStatus, MoveStep, StartupPhase};
pub use orbist_domain::tasks::AttemptId;
pub use orders::{OrderError, accept_request, approve, request, revoke, spend};
pub use replica::{Link, Replica, ReplicaError};
pub use session::{SessionError, exchange, serve};

const PROGRESS_STEPS: &str = "progress-steps";
const CAPABILITIES: &[&str] = &["assignment", "heartbeat", "reconcile", PROGRESS_STEPS];
