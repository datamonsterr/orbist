pub mod backup;
pub mod checkpoint;
pub mod consensus;
mod control;
mod coordinator;
pub mod delivery;
mod device;
mod durable;
mod election;
mod installs;
mod jobs;
mod movement;
mod orders;
mod persisted;
mod replica;
mod session;
pub mod transfer;
mod wire;

pub use checkpoint::{
    CHECKPOINT_FORMAT, Captured, Checkpoint, CheckpointError, Package, RECOVERY_TARGET,
    TurnEvidence, Unsent, capture, hex, receive, received, restore, unsent,
};
pub use consensus::witness::{CloudWitness, RemoteWitness};
pub use consensus::{Fence, FenceReceipt, Takeover, Topology};
pub use control::{ControlState, Controlled, WorkerVersion};
pub use coordinator::enrollment;
pub use coordinator::{
    Assignment, Coordinator, CoordinatorError, Execution, Liveness, MemberStatus, Session,
};
pub use election::{Tick, Watchdog};
pub use wire::{Caller, Follower, Relay, Remote, Reply, Request, route, serve_replica};
pub const CONSENT_GATE: &str = "consent-gate";
pub use device::Device;
pub use durable::{Durable, Replicated};
pub use installs::{
    Applied, ApplyError, FileInstaller, Installer, applied_settings, apply_setting,
};
pub use jobs::{
    Cleanup, Identity, Job, Processes, cleanup_jobs, cleanup_matching, forget_job, register_job,
};
pub use movement::{HomeMove, MoveError, MoveStatus, MoveStep, Project, StartupPhase};
pub use orbist_domain::tasks::AttemptId;
pub use orders::{
    Approval, OrderError, accept_request, approvals, approve, expire, request, requests,
    reserve_launch, revoke, spend, spending, standing,
};
pub use replica::{Election, Link, Replica, ReplicaError};
pub use session::{SessionError, exchange, serve};

const PROGRESS_STEPS: &str = "progress-steps";
const ATTEMPT_WITHDRAWAL: &str = "attempt-withdrawal";
const DRIVER_DISCOVERY: &str = "driver-discovery";
const CAPABILITIES: &[&str] = &[
    DRIVER_DISCOVERY,
    orbist_protocol::workload::EXECUTION,
    orbist_protocol::workload::BUSY_CHECKOUT,
    "assignment",
    "heartbeat",
    "reconcile",
    PROGRESS_STEPS,
    ATTEMPT_WITHDRAWAL,
    orbist_protocol::PROJECT_GRANTS,
    CONSENT_GATE,
    orbist_protocol::STEERING,
    orbist_protocol::QUOTA_READER,
    orbist_protocol::control::SETTINGS,
    orbist_protocol::DEVICE_CONTROL,
    orbist_protocol::DEVICE_RESTART,
];
