use orbist_fleet::SessionError;
use orbist_protocol::Refusal;

const DUPLICATE_ENROLLMENT: &str = ". To resume, restart the worker with the same --state directory it enrolled with; no new offer is needed. To enroll again, revoke it on the coordinator first with `orbist --headless retire start <NODE>` (or `orbist --headless retire emergency-revoke <NODE> --reason <TEXT>` for a lost machine), then join with a fresh offer";

pub(super) fn session_hint(error: &SessionError) -> &'static str {
    orbist_trace::skip!("Pure text lookup for an error the caller already reports");
    match error {
        SessionError::Refused { reason, .. } => refusal_hint(*reason).unwrap_or(""),
        _ => "",
    }
}

fn refusal_hint(reason: Refusal) -> Option<&'static str> {
    orbist_trace::skip!("Pure text lookup for an error the caller already reports");
    match reason {
        Refusal::DuplicateEnrollment => Some(DUPLICATE_ENROLLMENT),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_enrollment_explains_recovery() {
        let text = crate::run::RunError::Session(SessionError::Refused {
            reason: Refusal::DuplicateEnrollment,
            detail: None,
        })
        .to_string();
        assert_eq!(
            text,
            "refused: device is already enrolled. To resume, restart the worker with the same --state directory it enrolled with; no new offer is needed. To enroll again, revoke it on the coordinator first with `orbist --headless retire start <NODE>` (or `orbist --headless retire emergency-revoke <NODE> --reason <TEXT>` for a lost machine), then join with a fresh offer"
        );
    }

    #[test]
    fn other_refusals_are_unchanged() {
        let error = SessionError::Refused {
            reason: Refusal::StaleGeneration,
            detail: None,
        };
        assert_eq!(session_hint(&error), "");
        let text = crate::run::RunError::Session(error).to_string();
        assert_eq!(
            text,
            SessionError::Refused {
                reason: Refusal::StaleGeneration,
                detail: None,
            }
            .to_string()
        );
    }
}
