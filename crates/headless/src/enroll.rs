pub mod guidance;
pub mod identity;
pub mod service;
pub mod state;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub use guidance::{NetworkScope, RouteGuidanceError, RouteKind, assess_route};
pub use guidance::{RouteCandidate, plan_enrollment_routes};
#[cfg(test)]
pub use identity::{DEVICE_ID_FILE, device_id};
#[cfg(test)]
pub use service::{
    EnrollErrorCode, EnrollFlowError, complete_pinned_pairing, serve_enrollment_connection,
};
pub use service::{
    EnrollWireReply, EnrollWireRequest, PrepareConfig, PreparedEnrollment, apply_status_update,
    build_retrieval, exchange_wire_request, handle_wire_request, prepare_or_resume,
    recv_enroll_frame, send_enroll_frame,
};
#[cfg(test)]
pub use state::EnrollmentPhase;
pub use state::{clear, load};
