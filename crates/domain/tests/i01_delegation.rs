#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use orbist_domain::{
    plan::{Plan, PlanError, Step, StepState},
    tasks::TaskId,
};

fn id(name: &str) -> TaskId {
    TaskId(name.into())
}

fn step(name: &str, parents: &[&str], tags: &[&str]) -> Step {
    Step {
        id: id(name),
        work: format!("do {name}"),
        parents: parents.iter().copied().map(id).collect(),
        tags: tags.iter().map(|&tag| tag.to_owned()).collect(),
    }
}

fn diamond() -> Vec<Step> {
    vec![
        step("root", &[], &["base"]),
        step("left", &["root"], &["ui"]),
        step("right", &["root"], &[]),
        step("join", &["left", "right"], &["release"]),
    ]
}

#[test]
fn dependency_readiness() {
    let mut cyclic = diamond();
    cyclic[0].parents.insert(id("join"));
    assert_eq!(Plan::new(cyclic.clone()), Err(PlanError::Cycle));
    assert_eq!(
        Plan::new([step("a", &["ghost"], &[])]),
        Err(PlanError::MissingParent(id("ghost")))
    );
    assert_eq!(
        Plan::new([step("a", &[], &[]), step("a", &[], &[])]),
        Err(PlanError::Duplicate(id("a")))
    );

    let mut plan = Plan::new(diamond()).unwrap();
    assert_eq!(plan.release(), [id("root")]);
    assert_eq!(plan.release(), []);
    assert_eq!(
        plan.succeed(&id("join")),
        Err(PlanError::NotReady(id("join")))
    );
    assert_eq!(
        plan.succeed(&id("root")).unwrap(),
        [id("left"), id("right")]
    );
    assert_eq!(plan.succeed(&id("right")).unwrap(), []);
    assert_eq!(plan.succeed(&id("left")).unwrap(), [id("join")]);
    assert_eq!(
        plan.succeed(&id("left")),
        Err(PlanError::NotReady(id("left")))
    );

    let before = plan.clone();
    assert_eq!(plan.revise(cyclic), Err(PlanError::Cycle));
    assert_eq!(plan, before);

    let mut edited = diamond();
    edited[1].work = "do left differently".into();
    edited[1].tags = BTreeSet::new();
    assert_eq!(plan.revise(edited).unwrap(), [id("left")]);
    assert_eq!(plan.revision(), 2);
    assert_eq!(plan.state(&id("root")), Some(StepState::Succeeded));
    assert_eq!(plan.state(&id("right")), Some(StepState::Succeeded));
    assert_eq!(plan.state(&id("join")), Some(StepState::Waiting));
    assert!(plan.tags(&id("left")).unwrap().contains("ui"));
    assert!(plan.tags(&id("join")).unwrap().contains("release"));
    assert_eq!(plan.succeed(&id("left")).unwrap(), [id("join")]);

    let mut broken = Plan::new(diamond()).unwrap();
    broken.release();
    broken.succeed(&id("root")).unwrap();
    broken.fail(&id("left")).unwrap();
    assert_eq!(broken.state(&id("join")), Some(StepState::Blocked));
    assert_eq!(broken.succeed(&id("right")).unwrap(), []);
    assert_eq!(broken.state(&id("join")), Some(StepState::Blocked));
}
