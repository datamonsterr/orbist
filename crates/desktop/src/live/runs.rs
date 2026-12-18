use std::time::{SystemTime, UNIX_EPOCH};

use orbist_protocol::{CrewStatus, PlanStepState, RunView};

use crate::card::StepState;
use crate::model::{CrewState, Crewmate, Event, Provider};

pub(super) const fn state_of(status: CrewStatus) -> CrewState {
    orbist_trace::skip!("Pure mapping from protocol CrewStatus to desktop CrewState");
    match status {
        CrewStatus::Queued => CrewState::Queued,
        CrewStatus::Blocked => CrewState::Blocked,
        CrewStatus::Asking => CrewState::Asking,
        CrewStatus::Working => CrewState::Working,
        CrewStatus::Landed => CrewState::Landed,
        CrewStatus::Failed => CrewState::Failed,
    }
}

pub(super) const fn step_state_of(state: PlanStepState) -> StepState {
    orbist_trace::skip!("Pure mapping from protocol PlanStepState to desktop StepState");
    match state {
        PlanStepState::Succeeded => StepState::Done,
        PlanStepState::Working => StepState::Current,
        PlanStepState::Waiting | PlanStepState::Ready | PlanStepState::Blocked => {
            StepState::Waiting
        }
        PlanStepState::Failed => StepState::Failed,
    }
}

pub(super) fn note_of(state: CrewState, run: Option<&RunView>) -> String {
    orbist_trace::skip!("Pure fallback note selection for a live crewmate");
    match (state, run) {
        (CrewState::Landed | CrewState::Failed, Some(run)) => run.detail.clone(),
        (CrewState::Working, _) => tr!("Working").to_owned(),
        (CrewState::Blocked, _) => tr!("Blocked").to_owned(),
        _ => tr!("Waiting for a computer to run it").to_owned(),
    }
}

pub(super) fn provider_of(run: &RunView) -> Provider {
    match run.provider.as_str() {
        "codex" => Provider::Codex,
        "antigravity" => Provider::Antigravity,
        _ => Provider::Claude,
    }
}

pub(super) fn event_of(crew: &Crewmate, run: &RunView) -> Option<Event> {
    orbist_trace::skip!("Pure activity event projection for a live crewmate");
    let text = match crew.state {
        CrewState::Working => tr!("started"),
        CrewState::Landed => tr!("landed, ready to review"),
        CrewState::Failed => tr!("failed"),
        CrewState::Queued | CrewState::Blocked | CrewState::Asking => return None,
    };
    let since = if run.ended == 0 {
        run.started
    } else {
        run.ended
    };
    Some(Event {
        key: crew.key.clone(),
        text: text.to_owned(),
        age: age(seconds().saturating_sub(since)),
        state: crew.state,
    })
}

fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn age(seconds: u64) -> String {
    match seconds {
        0..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

pub(super) fn elapsed_of(run: &RunView) -> String {
    if run.started == 0 {
        return String::new();
    }
    let until = if run.ended == 0 { seconds() } else { run.ended };
    age(until.saturating_sub(run.started))
}
