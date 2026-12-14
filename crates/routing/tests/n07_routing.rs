#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use orbist_routing::{
    Admission, Connection, HoldReason, Priority, Resources, Slots, Task, WorkKind, Worker, rank,
    select_machine,
};

const TASK: Task<'static> = Task {
    required_permissions: &[],
    config: "v1",
    pinned_machine: None,
    kind: WorkKind::Agent,
    priority: Priority::Interactive,
    demand: Resources {
        cpu_millicores: 0,
        ram_mib: 0,
        disk_mib: 0,
        network_kbps: 0,
        gpu_milli_devices: 0,
    },
};

fn worker(quality: u32, active: u32) -> Worker<'static> {
    let slots = Slots {
        active,
        capacity: 4,
        interactive_reserve: 0,
    };
    Worker {
        permissions: &[],
        config: Some("v1"),
        trusted: true,
        connection: Connection::Local,
        agent_slots: slots,
        build_slots: slots,
        admission: Admission::UNRESTRICTED,
        quality,
    }
}

#[test]
fn replay_without_tokens() {
    let candidates = [
        ("delta", worker(1, 0)),
        ("bravo", worker(5, 2)),
        ("alpha", worker(5, 2)),
        ("charlie", worker(5, 1)),
        ("echo", worker(9, 4)),
    ];
    let expected = ["charlie", "alpha", "bravo", "delta"];
    for turn in 0..candidates.len() {
        let mut shuffled = candidates.to_vec();
        shuffled.rotate_left(turn);
        let workers: BTreeMap<_, _> = shuffled.into_iter().collect();
        assert_eq!(rank(&TASK, &workers).unwrap(), expected);
        assert_eq!(select_machine(&TASK, &workers), Ok("charlie"));
    }
    let preferred: BTreeMap<_, _> = [("alpha", worker(2, 3)), ("charlie", worker(1, 0))].into();
    assert_eq!(rank(&TASK, &preferred).unwrap(), ["alpha", "charlie"]);
    let full: BTreeMap<_, _> = [("echo", worker(9, 4))].into();
    assert_eq!(rank(&TASK, &full), Err(HoldReason::AtCapacity));
}
