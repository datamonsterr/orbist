#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};

use orbist_engine::execution::{
    Blocked, Capacity, Demand, Doubt, Judge, Launch, Machine, Preset, Station,
    TELEMETRY_FRESH_SECS, TELEMETRY_PROTOCOL, Telemetry, TelemetryReport, WorkKind, WorkerPressure,
    admit, judge, observe_worker, report_telemetry, report_worker, review_nodes, review_placement,
    route, set_capacity, set_demand, set_explicit_only, set_long_job,
};
use orbist_fleet::{Coordinator, Device, exchange};
use orbist_net::MemoryNetwork;
use orbist_protocol::{DeviceKey, NodeKey, PeerIdentity, Role, TailnetId, Timestamp};
use orbist_routing::{HoldReason, availability::HostAvailability};
use orbist_store::Store;

#[derive(Default)]
struct Stub {
    calls: u32,
}

impl Judge for Stub {
    fn choose(&mut self, _subject: &str, choices: &[&str]) -> Option<String> {
        self.calls += 1;
        choices.last().map(|choice| (*choice).to_owned())
    }
}

#[test]
fn judgments_survive_restart_until_the_task_or_policy_changes() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("orbist.redb");
    let mut small = Stub::default();
    let tied = ["left", "right"];
    let mut ask = |subject: &str, policy: u64| {
        let mut journal = Store::open(&path).unwrap();
        let chosen = judge(&mut journal, &mut small, subject, policy, &tied).unwrap();
        (chosen, small.calls)
    };
    assert_eq!(ask("fix the build", 1), (Some("right"), 1));
    assert_eq!(ask("fix the build", 1), (Some("right"), 1));
    assert_eq!(ask("fix the docs", 1), (Some("right"), 2));
    assert_eq!(ask("fix the build", 2), (Some("right"), 3));
}

fn identity(name: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId("team".into()),
        device_name: name.into(),
    }
}

fn coordinator() -> Coordinator {
    Coordinator::new(identity("home"), ([100, 64, 0, 1], 4100).into())
}

fn station(peer: &PeerIdentity) -> Station<'_> {
    Station {
        peer,
        online: true,
        machine: Machine {
            id: &peer.device_name,
            grants: BTreeSet::new(),
            applied: BTreeMap::new(),
            signed_in: BTreeSet::new(),
            unsupported: BTreeSet::new(),
        },
    }
}

fn sample(observed_at: u64) -> TelemetryReport {
    TelemetryReport {
        observed_at,
        protocol: TELEMETRY_PROTOCOL,
        telemetry: Telemetry::default(),
    }
}

fn launch<'a>(task: &'a str, portable: &'a BTreeSet<String>) -> Launch<'a> {
    Launch {
        task,
        needs: &[],
        portable,
        pinned: None,
        now: 100,
    }
}

#[test]
fn old_draft_rechecks_reachable_machine_and_preserves_manual_pin() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("journal");
    let mut db = Store::open(&path).unwrap();
    let home = coordinator();
    let stations = [station(home.identity())];
    let portable = BTreeSet::new();
    let mut task = launch("draft", &portable);
    let mut small = Stub::default();
    assert!(route(&mut db, &home, &task, &stations, &mut small).is_ok());
    set_explicit_only(&mut db, "home", true).unwrap();
    let review = review_placement(&mut db, &home, &task, &stations, &mut small);
    assert!(matches!(review.decision, Err(Blocked::ExplicitOnly)));
    assert!(review.reasons["home"].contains("pin"));
    task.pinned = Some("home");
    assert!(matches!(
        report_telemetry(&mut db, &home, home.identity(), &sample(101), 100),
        Err(Blocked::Distrusted(Doubt::Stale))
    ));
    report_telemetry(&mut db, &home, home.identity(), &sample(100), 100).unwrap();
    assert!(route(&mut db, &home, &task, &stations, &mut small).is_ok());
    drop(db);
    let mut db = Store::open(&path).unwrap();
    for now in [99, 101 + TELEMETRY_FRESH_SECS] {
        task.now = now;
        assert!(matches!(
            admit(&mut db, &home, &task, &stations, &mut small),
            Err(Blocked::Distrusted(Doubt::Stale))
        ));
    }
    report_telemetry(&mut db, &home, home.identity(), &sample(task.now), task.now).unwrap();
    set_capacity(
        &mut db,
        "home",
        &Capacity {
            preset: Preset::Paused,
            ..Capacity::default()
        },
    )
    .unwrap();
    assert!(matches!(
        admit(&mut db, &home, &task, &stations, &mut small),
        Err(Blocked::Held(HoldReason::Paused))
    ));
}

#[test]
fn worker_pressure_and_reserved_slots_survive_restart_without_double_counting() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("journal");
    let mut db = Store::open(&path).unwrap();
    let home = coordinator();
    let stations = [station(home.identity())];
    let portable = BTreeSet::new();
    let mut small = Stub::default();
    set_capacity(
        &mut db,
        "home",
        &Capacity {
            agents: 3,
            builds: 1,
            ..Capacity::default()
        },
    )
    .unwrap();
    let first = launch("first", &portable);
    admit(&mut db, &home, &first, &stations, &mut small).unwrap();
    let pressure = WorkerPressure {
        agents: 1,
        setup_agents: 1,
        queued_agents: 1,
        setup_builds: 1,
        ..WorkerPressure::default()
    };
    let observation = observe_worker(
        &mut db,
        &home.identity().node_key,
        sample(100),
        pressure,
        false,
    )
    .unwrap();
    report_worker(&mut db, &home, home.identity(), &observation, 100).unwrap();
    let second = launch("second", &portable);
    admit(&mut db, &home, &second, &stations, &mut small).unwrap();
    drop(db);
    let mut db = Store::open(&path).unwrap();
    assert!(matches!(
        admit(&mut db, &home, &second, &stations, &mut small),
        Err(Blocked::Running)
    ));
    let third = launch("third", &portable);
    for kind in [WorkKind::Agent, WorkKind::Build] {
        set_demand(
            &mut db,
            third.task,
            &Demand {
                kind,
                ..Demand::default()
            },
        )
        .unwrap();
        assert!(matches!(
            admit(&mut db, &home, &third, &stations, &mut small),
            Err(Blocked::Held(HoldReason::AtCapacity))
        ));
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn only_long_work_prefers_worker_history_despite_absent_viewer() {
    let folder = tempfile::tempdir().unwrap();
    let mut db = Store::open(&folder.path().join("journal")).unwrap();
    let mut worker = Store::open(&folder.path().join("worker")).unwrap();
    let mut home = coordinator();
    let peer = identity("server");
    let net = MemoryNetwork::new();
    let local = net.bind(home.identity().clone(), ([100, 64, 0, 1], 4100).into());
    let remote = net.bind(peer.clone(), ([100, 64, 0, 2], 4100).into());
    let mut device = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
    device.accept_offer(
        home.issue_offer("server", Role::Worker, Timestamp(1_000_000))
            .unwrap(),
    );
    exchange(&mut home, &local, &mut device, &remote, Timestamp(1))
        .await
        .unwrap();
    let now = 72 * 3600;
    let pressure = WorkerPressure {
        agents: 1,
        ..WorkerPressure::default()
    };
    for time in (0..now).step_by(900) {
        observe_worker(&mut worker, &peer.node_key, sample(time), pressure, true).unwrap();
    }
    drop(worker);
    let mut worker = Store::open(&folder.path().join("worker")).unwrap();
    let observation =
        observe_worker(&mut worker, &peer.node_key, sample(now), pressure, true).unwrap();
    assert_eq!(observation.availability, HostAvailability::AlwaysOn);
    report_worker(&mut db, &home, &peer, &observation, now).unwrap();
    let stations = [station(home.identity()), station(&peer)];
    let portable = BTreeSet::new();
    let task = Launch {
        now,
        ..launch("long", &portable)
    };
    let mut small = Stub::default();
    assert_eq!(
        route(&mut db, &home, &task, &stations, &mut small)
            .unwrap()
            .machine,
        "home"
    );
    set_long_job(&mut db, task.task, true).unwrap();
    let review = review_placement(&mut db, &home, &task, &stations, &mut small);
    assert_eq!(review.decision.unwrap().machine, "server");
    assert!(review.reasons["server"].contains("72 hours"));
    let reset = observe_worker(&mut worker, &peer.node_key, sample(now), pressure, false).unwrap();
    assert_eq!(reset.availability, HostAvailability::Learning);
    report_worker(&mut db, &home, &peer, &reset, now).unwrap();
    assert_eq!(
        route(&mut db, &home, &task, &stations, &mut small)
            .unwrap()
            .machine,
        "home"
    );
}

#[test]
fn node_review_honors_pins_and_excludes_paused_workers_after_refresh() {
    use orbist_engine::desktop::Journal;
    let folder = tempfile::tempdir().unwrap();
    let store = Store::open(&folder.path().join("journal")).unwrap();
    let mut home =
        Coordinator::restore(identity("home"), ([100, 64, 0, 1], 4100).into(), store).unwrap();
    let nodes = [home.identity().node_key.clone()];
    let draft = review_nodes(&home, "task", &nodes, None, 100).unwrap();
    assert_eq!(draft.node.as_ref(), Some(&nodes[0]));
    let missing = NodeKey("missing".into());
    assert!(matches!(
        review_nodes(&home, "task", &nodes, Some(&missing), 100)
            .unwrap()
            .decision,
        Err(Blocked::MachineGone)
    ));
    set_capacity(
        &mut Journal(&mut home),
        "home",
        &Capacity {
            preset: Preset::Paused,
            ..Capacity::default()
        },
    )
    .unwrap();
    let refreshed = review_nodes(&home, "task", &nodes, Some(&nodes[0]), 101).unwrap();
    assert_eq!(refreshed.node, None);
    assert!(refreshed.reasons["home"].contains("paused"));
}

#[test]
fn concurrent_submissions_cannot_claim_the_same_last_slot() {
    use std::sync::{Barrier, Mutex};
    let folder = tempfile::tempdir().unwrap();
    let mut db = Store::open(&folder.path().join("journal")).unwrap();
    set_capacity(
        &mut db,
        "home",
        &Capacity {
            agents: 1,
            ..Capacity::default()
        },
    )
    .unwrap();
    let db = Mutex::new(db);
    let barrier = Barrier::new(2);
    std::thread::scope(|scope| {
        let contenders = ["one", "two"].map(|id| {
            let db = &db;
            let barrier = &barrier;
            scope.spawn(move || {
                let home = coordinator();
                let portable = BTreeSet::new();
                let task = launch(id, &portable);
                barrier.wait();
                match admit(
                    &mut *db.lock().unwrap(),
                    &home,
                    &task,
                    &[station(home.identity())],
                    &mut Stub::default(),
                ) {
                    Ok(_) => true,
                    Err(error) => {
                        assert!(matches!(error, Blocked::Held(HoldReason::AtCapacity)));
                        false
                    }
                }
            })
        });
        let [one, two] = contenders.map(|thread| thread.join().unwrap());
        assert_ne!(one, two);
    });
}
