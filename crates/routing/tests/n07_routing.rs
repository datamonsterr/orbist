#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use orbist_routing::{
    Admission, Connection, HoldReason, Priority, Resources, Slots, Task, WorkKind, Worker,
    forecast::{Quota, Shortage, Subscription, estimate, plan},
    judgment::{Judged, residual},
    presets::{Dimension, Limits, Preset, Reading, admission},
    rank,
    reuse::{Offer, Session, prefer},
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

fn idle() -> Reading {
    let dimension = Dimension {
        used: 20,
        total: 100,
        cap: None,
    };
    Reading {
        preset: Preset::Dedicated,
        cpu: dimension,
        ram: dimension,
        disk: dimension,
        network: dimension,
        gpu: dimension,
        battery_percent: None,
        celsius: 40,
        hour: 12,
    }
}

fn placed(reading: &Reading, limits: Limits, demand: Resources) -> Result<(), HoldReason> {
    let mut machine = worker(1, 0);
    machine.admission = admission(reading, &limits);
    let task = Task { demand, ..TASK };
    select_machine(&task, &[("only", machine)].into()).map(drop)
}

const OPEN: Limits = Limits {
    min_battery_percent: 30,
    max_celsius: 80,
    hours: None,
};

#[test]
fn enforce_resource_bounds() {
    type Dimensioned = (
        fn(u64) -> Resources,
        fn(&mut Reading) -> &mut Dimension,
        HoldReason,
    );
    let none = Resources::default;
    let dimensions: [Dimensioned; 5] = [
        (
            |cpu_millicores| Resources {
                cpu_millicores,
                ..Resources::default()
            },
            |reading| &mut reading.cpu,
            HoldReason::CpuLimit,
        ),
        (
            |ram_mib| Resources {
                ram_mib,
                ..Resources::default()
            },
            |reading| &mut reading.ram,
            HoldReason::RamLimit,
        ),
        (
            |disk_mib| Resources {
                disk_mib,
                ..Resources::default()
            },
            |reading| &mut reading.disk,
            HoldReason::DiskLimit,
        ),
        (
            |network_kbps| Resources {
                network_kbps,
                ..Resources::default()
            },
            |reading| &mut reading.network,
            HoldReason::NetworkLimit,
        ),
        (
            |gpu_milli_devices| Resources {
                gpu_milli_devices,
                ..Resources::default()
            },
            |reading| &mut reading.gpu,
            HoldReason::GpuLimit,
        ),
    ];
    for (demand, dimension, reason) in dimensions {
        for (preset, room) in [
            (Preset::Dedicated, 80),
            (Preset::Balanced, 55),
            (Preset::Background, 30),
        ] {
            let reading = Reading { preset, ..idle() };
            assert_eq!(placed(&reading, OPEN, demand(room - 1)), Ok(()));
            assert_eq!(placed(&reading, OPEN, demand(room)), Ok(()));
            assert_eq!(placed(&reading, OPEN, demand(room + 1)), Err(reason));
        }
        let mut capped = idle();
        dimension(&mut capped).cap = Some(50);
        assert_eq!(placed(&capped, OPEN, demand(30)), Ok(()));
        assert_eq!(placed(&capped, OPEN, demand(31)), Err(reason));
        dimension(&mut capped).cap = Some(10);
        assert_eq!(placed(&capped, OPEN, demand(1)), Err(reason));
    }
    let paused = Reading {
        preset: Preset::Paused,
        ..idle()
    };
    assert_eq!(placed(&paused, OPEN, none()), Err(HoldReason::Paused));
}

#[test]
fn constrain_power_hours() {
    let night = Limits {
        hours: Some((22, 6)),
        ..OPEN
    };
    let fits = |battery_percent, celsius, hour, limits: Limits| {
        let reading = Reading {
            battery_percent,
            celsius,
            hour,
            ..idle()
        };
        placed(&reading, limits, Resources::default())
    };
    assert_eq!(fits(Some(30), 80, 12, OPEN), Ok(()));
    assert_eq!(fits(Some(29), 80, 12, OPEN), Err(HoldReason::Battery));
    assert_eq!(fits(None, 81, 12, OPEN), Err(HoldReason::Thermal));
    assert_eq!(fits(None, 80, 12, OPEN), Ok(()));
    for (hour, open) in [(21, false), (22, true), (0, true), (5, true), (6, false)] {
        assert_eq!(fits(None, 40, hour, night).is_ok(), open, "hour {hour}");
    }
    let day = Limits {
        hours: Some((9, 17)),
        ..OPEN
    };
    assert_eq!(fits(None, 40, 8, day), Err(HoldReason::OutsideSchedule));
    assert_eq!(fits(None, 40, 9, day), Ok(()));
}

fn subscription(account: &str, quota: Quota, resets_in: Option<u64>) -> Subscription<'_> {
    Subscription {
        account,
        quota,
        resets_in,
    }
}

#[test]
fn forecast_subscription_fit() {
    let plans = [
        subscription("later", Quota::Fresh(100), Some(900)),
        subscription("sooner", Quota::Fresh(60), Some(100)),
        subscription("stale", Quota::Stale(1000), Some(1)),
        subscription("unknown", Quota::Unknown, None),
    ];
    assert_eq!(plan(50, &plans), Ok("sooner"));
    assert_eq!(plan(60, &plans), Ok("sooner"));
    assert_eq!(plan(61, &plans), Ok("later"));
    assert_eq!(
        plan(101, &plans),
        Err(Shortage {
            demand: 101,
            resets_in: Some(100),
        })
    );
    assert_eq!(
        plan(1, &plans[2..]),
        Err(Shortage {
            demand: 1,
            resets_in: None,
        })
    );
    assert_eq!(
        plan(1, &plans[3..]),
        Err(Shortage {
            demand: 1,
            resets_in: None,
        })
    );
}

#[test]
fn require_local_samples() {
    let plans = [
        subscription("small", Quota::Fresh(20), Some(10)),
        subscription("large", Quota::Fresh(100), Some(90)),
    ];
    let history = [50, 52, 9000, 48, 51];
    let demand = |samples: usize| estimate(&history[..samples], 5, 10);

    assert_eq!(demand(0), 10);
    assert_eq!(demand(4), 10);
    assert_eq!(plan(demand(4), &plans), Ok("small"));
    assert_eq!(demand(5), 51);
    assert_eq!(plan(demand(5), &plans), Ok("large"));
    assert_eq!(estimate(&[], 0, 10), 10);
}

fn offer(id: &str, quality: u32, expected_retries: u32, cost: u64) -> Offer<'_> {
    Offer {
        id,
        quality,
        expected_retries,
        cost,
        warm: None,
        local_files: false,
    }
}

#[test]
fn reuse_compatible_context() {
    let cold = offer("cold", 5, 1, 1);
    let warm = Offer {
        warm: Some(Session::Authorized),
        local_files: true,
        ..offer("warm", 5, 1, 9)
    };
    let pick = |offers: &[Offer<'static>]| prefer(offers).map(|pick| (pick.id, pick.reuse_session));
    assert_eq!(pick(&[cold, warm]), Some(("warm", true)));

    let foreign = Offer {
        warm: Some(Session::Unauthorized),
        ..offer("foreign", 5, 1, 9)
    };
    assert_eq!(pick(&[cold, foreign]), Some(("cold", false)));
    assert_eq!(pick(&[foreign]), Some(("foreign", false)));

    let local = Offer {
        local_files: true,
        ..offer("local", 5, 1, 9)
    };
    assert_eq!(pick(&[cold, local]), Some(("local", false)));
    assert_eq!(
        pick(&[warm, offer("steady", 5, 0, 9)]),
        Some(("steady", false))
    );
    assert_eq!(
        pick(&[warm, offer("better", 6, 4, 9)]),
        Some(("better", false))
    );
    assert_eq!(pick(&[]), None);
}

#[test]
fn resolve_only_ambiguity() {
    let mut calls = 0;
    let mut ask = |answer: &'static str| {
        calls += 1;
        Some(answer.to_owned())
    };
    assert_eq!(residual(&[], None, |_| ask("a")), None);
    assert_eq!(
        residual(&["only"], None, |_| ask("a")),
        Some(Judged {
            id: "only",
            fresh: false
        })
    );
    assert_eq!(
        residual(&["left", "right"], None, |_| ask("right")),
        Some(Judged {
            id: "right",
            fresh: true
        })
    );
    assert_eq!(
        residual(&["left", "right"], None, |_| ask("paused")),
        Some(Judged {
            id: "left",
            fresh: false
        })
    );
    assert_eq!(
        residual(&["left", "right"], None, |_| None),
        Some(Judged {
            id: "left",
            fresh: false
        })
    );
    assert_eq!(calls, 2);
}

#[test]
fn reuse_valid_judgment() {
    let reused = residual(&["left", "right"], Some("right"), |_| panic!("asked again"));
    assert_eq!(
        reused,
        Some(Judged {
            id: "right",
            fresh: false
        })
    );
    let outdated = residual(&["left", "middle"], Some("right"), |choices| {
        choices.last().map(|choice| (*choice).to_owned())
    });
    assert_eq!(
        outdated,
        Some(Judged {
            id: "middle",
            fresh: true
        })
    );
}
