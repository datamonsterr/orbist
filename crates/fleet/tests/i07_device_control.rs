#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::net::SocketAddr;

use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_fleet::{ControlState, Coordinator, Device, exchange};
use orbist_net::{MemoryNetwork, MemoryTransport, Transport};
use orbist_protocol::{
    AttemptState, DeviceControl, DeviceKey, NodeKey, PeerIdentity, Role, TailnetId, Timestamp,
};
use orbist_store::Store;

fn bind(network: &MemoryNetwork, name: &str, last: u8) -> MemoryTransport {
    let identity = PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId("team".to_owned()),
        device_name: name.to_owned(),
    };
    network.bind(identity, SocketAddr::from(([100, 64, 4, last], 4100)))
}

#[tokio::test(start_paused = true)]
async fn a_failed_update_is_reported_and_can_be_retried() {
    let network = MemoryNetwork::new();
    let home = bind(&network, "home", 1);
    let worker = bind(&network, "box", 2);
    let node = worker.local_identity().node_key.clone();
    let store = Store::open(&common::scratch("control").join("orbist.redb")).unwrap();
    let mut coordinator =
        Coordinator::restore(home.local_identity().clone(), home.local_address(), store).unwrap();
    let mut device = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
    let offer = coordinator
        .issue_offer("box", Role::Worker, Timestamp(1_000_000))
        .unwrap();
    device.accept_offer(offer);
    let update = DeviceControl::Update {
        version: "2.0.0".to_owned(),
    };
    exchange(&mut coordinator, &home, &mut device, &worker, Timestamp(0))
        .await
        .unwrap();

    for (attempt, failure) in [Some("checksum mismatch".to_owned()), None]
        .into_iter()
        .enumerate()
    {
        coordinator.order_control(&node, update.clone()).unwrap();
        exchange(&mut coordinator, &home, &mut device, &worker, Timestamp(1))
            .await
            .unwrap();
        let order = device.take_control().unwrap();
        assert_eq!(order.action, update, "attempt {attempt}");
        exchange(&mut coordinator, &home, &mut device, &worker, Timestamp(2))
            .await
            .unwrap();
        assert!(device.take_control().is_none());
        device.report_control(order.id, failure.clone());
        exchange(&mut coordinator, &home, &mut device, &worker, Timestamp(3))
            .await
            .unwrap();
        let expected = failure.map_or(ControlState::Done, ControlState::Failed);
        assert_eq!(
            coordinator.control(&node).unwrap().map(|known| known.state),
            Some(expected)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_moved_attempt_is_withdrawn_from_its_old_device() {
    let network = MemoryNetwork::new();
    let home = bind(&network, "home", 1);
    let old = bind(&network, "left", 2);
    let new = bind(&network, "right", 3);
    let store = Store::open(&common::scratch("withdraw").join("orbist.redb")).unwrap();
    let mut coordinator =
        Coordinator::restore(home.local_identity().clone(), home.local_address(), store).unwrap();
    let mut devices = Vec::new();
    for (name, transport) in [("left", &old), ("right", &new)] {
        let mut device = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
        device.accept_offer(
            coordinator
                .issue_offer(name, Role::Worker, Timestamp(1_000_000))
                .unwrap(),
        );
        exchange(
            &mut coordinator,
            &home,
            &mut device,
            transport,
            Timestamp(0),
        )
        .await
        .unwrap();
        devices.push(device);
    }
    let attempt = |number: &str| AttemptRef {
        task_id: TaskId("t".to_owned()),
        attempt_id: AttemptId(number.to_owned()),
    };
    let left = old.local_identity().node_key.clone();
    let right = new.local_identity().node_key.clone();
    coordinator.assign(&left, attempt("1")).unwrap();
    exchange(&mut coordinator, &home, &mut devices[0], &old, Timestamp(1))
        .await
        .unwrap();
    coordinator
        .supersede(&attempt("1"), &right, attempt("2"), &[])
        .unwrap();

    for time in [2, 3] {
        exchange(
            &mut coordinator,
            &home,
            &mut devices[0],
            &old,
            Timestamp(time),
        )
        .await
        .unwrap();
    }

    let held = coordinator.status(&left, Timestamp(3)).unwrap();
    assert_eq!(held.running, Vec::<AttemptRef>::new());
    assert!(
        coordinator
            .supersede(&attempt("1"), &right, attempt("3"), &[])
            .is_err()
    );
}

#[tokio::test(start_paused = true)]
async fn only_an_unoffered_assignment_is_released() {
    let network = MemoryNetwork::new();
    let home = bind(&network, "home", 1);
    let worker = bind(&network, "box", 2);
    let node = worker.local_identity().node_key.clone();
    let directory = common::scratch("release");
    let open = || Store::open(&directory.join("orbist.redb")).unwrap();
    let mut coordinator =
        Coordinator::restore(home.local_identity().clone(), home.local_address(), open()).unwrap();
    let mut device = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
    device.accept_offer(
        coordinator
            .issue_offer("box", Role::Worker, Timestamp(1_000_000))
            .unwrap(),
    );
    exchange(&mut coordinator, &home, &mut device, &worker, Timestamp(0))
        .await
        .unwrap();
    let attempt = |task: &str| AttemptRef {
        task_id: TaskId(task.to_owned()),
        attempt_id: AttemptId("1".to_owned()),
    };
    coordinator.assign(&node, attempt("held")).unwrap();
    coordinator
        .release_unoffered(&node, &attempt("held"))
        .unwrap();
    coordinator.assign(&node, attempt("sent")).unwrap();
    exchange(&mut coordinator, &home, &mut device, &worker, Timestamp(1))
        .await
        .unwrap();

    assert!(
        coordinator
            .release_unoffered(&node, &attempt("sent"))
            .is_err()
    );
    drop(coordinator);
    let restored =
        Coordinator::restore(home.local_identity().clone(), home.local_address(), open()).unwrap();
    assert!(restored.assignment(&attempt("held")).is_none());
    assert!(restored.assignment(&attempt("sent")).is_some());
}

fn pending(coordinator: &Coordinator, attempt: &AttemptRef) -> bool {
    coordinator
        .assignment(attempt)
        .is_some_and(|assignment| assignment.state == AttemptState::Pending)
}

#[tokio::test(start_paused = true)]
async fn a_worker_gets_no_work_until_its_version_matches() {
    let network = MemoryNetwork::new();
    let home = bind(&network, "home", 1);
    let worker = bind(&network, "box", 2);
    let node = worker.local_identity().node_key.clone();
    let store = Store::open(&common::scratch("matching").join("orbist.redb")).unwrap();
    let mut coordinator =
        Coordinator::restore(home.local_identity().clone(), home.local_address(), store).unwrap();
    let mut device = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
    device.accept_offer(
        coordinator
            .issue_offer("box", Role::Worker, Timestamp(1_000_000))
            .unwrap(),
    );
    exchange(&mut coordinator, &home, &mut device, &worker, Timestamp(0))
        .await
        .unwrap();
    coordinator.require_worker_version("2.0.0").unwrap();
    let attempt = AttemptRef {
        task_id: TaskId("t".to_owned()),
        attempt_id: AttemptId("1".to_owned()),
    };
    coordinator.assign(&node, attempt.clone()).unwrap();
    exchange(&mut coordinator, &home, &mut device, &worker, Timestamp(1))
        .await
        .unwrap();
    assert!(
        pending(&coordinator, &attempt),
        "offered before the version matched"
    );
    let order = device.take_control().unwrap();
    device.report_control(order.id, Some("manual upgrade".to_owned()));
    exchange(&mut coordinator, &home, &mut device, &worker, Timestamp(2))
        .await
        .unwrap();
    assert!(
        pending(&coordinator, &attempt),
        "offered to a refusing worker"
    );
    let [behind] = coordinator
        .worker_versions("2.0.0")
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(behind.name, "box");
    assert_eq!(
        behind.state,
        ControlState::Failed("manual upgrade".to_owned())
    );

    coordinator.require_worker_version("2.0.0").unwrap();
    assert_eq!(
        coordinator.control(&node).unwrap().unwrap().order.id,
        order.id,
        "asked again without being told to"
    );
    coordinator.ask_workers_again("2.0.0").unwrap();
    exchange(&mut coordinator, &home, &mut device, &worker, Timestamp(3))
        .await
        .unwrap();
    let again = device.take_control().unwrap();
    assert!(again.id > order.id);
    device.report_control(again.id, None);
    for tick in 4..6 {
        exchange(
            &mut coordinator,
            &home,
            &mut device,
            &worker,
            Timestamp(tick),
        )
        .await
        .unwrap();
    }
    assert!(!pending(&coordinator, &attempt));
}
