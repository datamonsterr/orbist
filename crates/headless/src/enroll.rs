pub mod guidance;
pub mod identity;
pub mod service;
pub mod state;
#[cfg(test)]
mod tests;

pub use guidance::{
    NetworkScope, RouteAssessment, RouteCandidate, RouteGuidanceError, RouteKind, assess_route,
    classify_ip, plan_enrollment_routes, valid_home_pin,
};
pub use identity::{DEVICE_ID_FILE, device_id, is_ecmascript_whitespace};
pub use service::{
    EnrollErrorCode, EnrollFlowError, EnrollWireReply, EnrollWireRequest, PrepareConfig,
    PreparedEnrollment, apply_status_update, build_pairing_accept, build_retrieval,
    complete_pinned_pairing, exchange_wire_request, handle_wire_request, prepare_or_resume,
    recv_enroll_frame, send_enroll_frame, serve_enrollment_connection,
};
pub use state::{EnrollmentPhase, PendingEnrollment, clear, load, save};
