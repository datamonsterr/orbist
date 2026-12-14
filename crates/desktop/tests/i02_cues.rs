use std::collections::BTreeSet;

use orbist_desktop::card::StepState;
use orbist_desktop::cues::{Cue, Health, RuleState};
use orbist_desktop::model::CrewState;
use orbist_desktop::sources::Tone;

fn distinct(cues: &[Cue]) {
    let shapes: BTreeSet<Cue> = cues.iter().copied().collect();
    assert_eq!(shapes.len(), cues.len(), "{cues:?}");
}

#[test]
fn every_state_has_a_cue_that_is_not_its_colour() {
    distinct(&CrewState::ALL.map(Cue::crew));
    distinct(
        &[
            StepState::Done,
            StepState::Current,
            StepState::Waiting,
            StepState::Failed,
        ]
        .map(Cue::step),
    );
    distinct(&[Tone::Fine, Tone::Warning, Tone::Failed].map(Cue::tone));
    distinct(
        &[
            RuleState::On,
            RuleState::Paused,
            RuleState::Draft,
            RuleState::Changed,
        ]
        .map(Cue::rule),
    );
    distinct(&[Health::Healthy, Health::Paused, Health::Failing].map(Cue::health));
}

#[test]
fn a_plan_step_reads_as_done_active_or_pending() {
    assert_eq!(StepState::in_plan(0, 2, false), StepState::Done);
    assert_eq!(StepState::in_plan(2, 2, false), StepState::Current);
    assert_eq!(StepState::in_plan(3, 2, false), StepState::Waiting);
    assert_eq!(StepState::in_plan(2, 2, true), StepState::Waiting);
}
