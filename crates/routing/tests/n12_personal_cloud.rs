use orbist_routing::{
    Admission, Connection, HoldReason, Pressure, Priority, Resources, Slots, Task, WorkKind,
    Worker, rank,
};
use std::collections::BTreeMap;

fn available() -> Worker<'static> {
    let slots = Slots {
        active: 1,
        capacity: 5,
        interactive_reserve: 1,
    };
    Worker {
        permissions: &[],
        config: Some("v1"),
        trusted: true,
        connection: Connection::Local,
        agent_slots: slots,
        build_slots: slots,
        admission: Admission::UNRESTRICTED,
        quality: 10,
    }
}

#[test]
fn pressure_limits() {
    let base = available();
    let pressure = Pressure {
        free_mib: 512,
        agent_limit: 2,
        build_limit: 3,
        agents: 1,
        builds: 1,
        battery_percent: Some(20),
        min_battery: 20,
        celsius: 80,
        max_celsius: 80,
    };
    let mut task = Task {
        required_permissions: &[],
        config: "v1",
        pinned_machine: Some("hot"),
        kind: WorkKind::Agent,
        priority: Priority::Interactive,
        demand: Resources {
            ram_mib: 512,
            ..Resources::default()
        },
    };
    let check = |task: &Task<'_>, pressure: Pressure| {
        let mut limited = base;
        pressure.constrain(&mut limited);
        rank(
            task,
            &BTreeMap::from([("hot", limited), ("safe", Worker { quality: 1, ..base })]),
        )
    };
    assert_eq!(check(&task, pressure), Ok(vec!["hot"]));
    for (sample, reason) in [
        (
            Pressure {
                free_mib: 511,
                ..pressure
            },
            HoldReason::RamLimit,
        ),
        (
            Pressure {
                battery_percent: Some(19),
                ..pressure
            },
            HoldReason::Battery,
        ),
        (
            Pressure {
                celsius: 81,
                ..pressure
            },
            HoldReason::Thermal,
        ),
        (
            Pressure {
                agent_limit: 0,
                ..pressure
            },
            HoldReason::AtCapacity,
        ),
    ] {
        assert_eq!(check(&task, sample), Err(reason));
        assert_eq!(
            check(
                &Task {
                    pinned_machine: None,
                    ..task
                },
                sample
            ),
            Ok(vec!["safe"])
        );
    }
    task.priority = Priority::Background { opted_in: true };
    assert_eq!(check(&task, pressure), Err(HoldReason::InteractiveReserve));
    let mut limited = base;
    limited.admission.ram.headroom = 100;
    Pressure {
        agents: 4,
        build_limit: 9,
        ..pressure
    }
    .constrain(&mut limited);
    assert_eq!(
        (
            limited.agent_slots.active,
            limited.agent_slots.capacity,
            limited.build_slots.capacity,
            limited.admission.ram.headroom
        ),
        (4, 2, 5, 100)
    );
}
