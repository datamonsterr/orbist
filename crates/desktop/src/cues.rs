use crate::card::StepState;
use crate::model::CrewState;
use crate::sources::Tone;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cue {
    Solid,
    Ring,
    Dashed,
    Check,
    Cross,
    Alert,
    Pause,
}

#[derive(Clone, Copy, Debug)]
pub enum RuleState {
    On,
    Paused,
    Draft,
    Changed,
}

#[derive(Clone, Copy, Debug)]
pub enum Health {
    Healthy,
    Paused,
    Failing,
}

impl Cue {
    #[must_use]
    pub const fn crew(state: CrewState) -> Self {
        orbist_trace::skip!("Pure non-colour cue mapping for crew state");
        match state {
            CrewState::Queued => Self::Dashed,
            CrewState::Blocked => Self::Pause,
            CrewState::Working => Self::Solid,
            CrewState::Asking => Self::Alert,
            CrewState::Failed => Self::Cross,
            CrewState::Landed => Self::Check,
        }
    }

    #[must_use]
    pub const fn step(state: StepState) -> Self {
        match state {
            StepState::Done => Self::Check,
            StepState::Current => Self::Solid,
            StepState::Waiting => Self::Ring,
            StepState::Failed => Self::Cross,
        }
    }

    #[must_use]
    pub const fn tone(tone: Tone) -> Self {
        match tone {
            Tone::Fine => Self::Solid,
            Tone::Warning => Self::Alert,
            Tone::Failed => Self::Cross,
        }
    }

    #[must_use]
    pub const fn rule(state: RuleState) -> Self {
        match state {
            RuleState::On => Self::Solid,
            RuleState::Paused => Self::Pause,
            RuleState::Draft => Self::Ring,
            RuleState::Changed => Self::Alert,
        }
    }

    #[must_use]
    pub const fn health(health: Health) -> Self {
        match health {
            Health::Healthy => Self::Solid,
            Health::Paused => Self::Pause,
            Health::Failing => Self::Cross,
        }
    }
}

impl StepState {
    #[must_use]
    pub const fn in_plan(step: u8, done: u8, landed: bool) -> Self {
        if step < done {
            Self::Done
        } else if step == done && !landed {
            Self::Current
        } else {
            Self::Waiting
        }
    }
}
