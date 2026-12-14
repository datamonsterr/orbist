#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use orbist_routing::{
    Admission, Connection, HoldReason, Priority, Resources, Slots, Task, WorkKind, Worker, rank,
    select_machine,
};

struct Example {
    candidate: &'static str,
    so_rank: u32,
    trusted: bool,
    permitted: bool,
    headroom_known: bool,
}

#[test]
fn compare_so_patterns() {
    let examples = [
        ("untrusted", 1, false, true, true),
        ("forbidden", 2, true, false, true),
        ("assumed", 3, true, true, false),
        ("first", 4, true, true, true),
        ("second", 5, true, true, true),
    ]
    .map(
        |(candidate, so_rank, trusted, permitted, headroom_known)| Example {
            candidate,
            so_rank,
            trusted,
            permitted,
            headroom_known,
        },
    );
    let workers: BTreeMap<_, _> = examples
        .iter()
        .map(|example| {
            let slots = Slots {
                active: 0,
                capacity: u32::from(example.headroom_known),
                interactive_reserve: 0,
            };
            let permissions: &[&str] = if example.permitted { &["run"] } else { &[] };
            let worker = Worker {
                permissions,
                config: Some("v1"),
                trusted: example.trusted,
                connection: Connection::Local,
                agent_slots: slots,
                build_slots: slots,
                admission: Admission::UNRESTRICTED,
                quality: 10 - example.so_rank,
            };
            (example.candidate, worker)
        })
        .collect();
    let task = Task {
        required_permissions: &["run"],
        config: "v1",
        pinned_machine: None,
        kind: WorkKind::Agent,
        priority: Priority::Interactive,
        demand: Resources::default(),
    };

    assert_eq!(rank(&task, &workers).unwrap(), ["first", "second"]);
    assert_eq!(select_machine(&task, &workers), Ok("first"));
    let pinned = Task {
        pinned_machine: Some("untrusted"),
        ..task
    };
    assert_eq!(
        select_machine(&pinned, &workers),
        Err(HoldReason::Untrusted)
    );
}
