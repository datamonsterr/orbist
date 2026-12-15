use std::{
    error::Error,
    fs,
    net::SocketAddr,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_fleet::{Coordinator, Device, Link, Replica, Replicated, SessionError, Topology, serve};
use orbist_net::{MemoryNetwork, MemoryTransport, Transport};
use orbist_protocol::{
    AttemptReport, AttemptState, DeviceKey, HomePin, Message, NodeKey, PeerIdentity, Refusal, Role,
    TailnetId, Timestamp,
    workload::{Batch, EXECUTION, Event, Order, Poll, Profile, Receipt, Started},
};
use orbist_remote::control::{Report, RunScope, Status};
use orbist_store::{Change, Record, Scope, Store};

type TestResult = Result<(), Box<dyn Error>>;

const LATER: Timestamp = Timestamp(10_000_000);
static NEXT_DIR: AtomicU32 = AtomicU32::new(0);

fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let unique = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "orbist-fleet-orders-{name}-{}-{unique}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&dir));
    fs::create_dir_all(&dir)?;
    Ok(dir.join("orbist.redb"))
}

fn identity(name: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId("acme".into()),
        device_name: name.into(),
    }
}

fn address(last: u8) -> SocketAddr {
    SocketAddr::from(([100, 64, 0, last], 4100))
}

fn attempt(task: &str, run: &str) -> AttemptRef {
    AttemptRef {
        task_id: TaskId(task.into()),
        attempt_id: AttemptId(run.into()),
    }
}

fn profile(grants: &[&str]) -> Profile {
    Profile {
        project: 7,
        repository: "orbist".into(),
        revision: 42,
        driver: "claude".into(),
        account: "acct-1".into(),
        grants: grants.iter().map(ToString::to_string).collect(),
    }
}

fn order(worker: &NodeKey, id: AttemptRef, prof: Profile) -> Order {
    Order {
        attempt: id,
        origin: "first-mate".into(),
        worker: worker.clone(),
        profile: prof,
        prompt: "implement feature".into(),
        instructions: vec!["be concise".into()],
        handoff: None,
    }
}

fn scope(worker: &NodeKey, id: &AttemptRef) -> RunScope {
    RunScope {
        origin: "first-mate".into(),
        task: id.task_id.0.clone(),
        run: id.attempt_id.0.clone(),
        worker: worker.0.clone(),
    }
}

fn stamp() -> Started {
    Started {
        machine: "box-1".into(),
        driver: "claude".into(),
        version: Some("1.2.3".into()),
        model: Some("sonnet".into()),
        options: vec!["--fast".into()],
        masked_account: "acct-***1".into(),
        permission: "workspace".into(),
        revision: 42,
        workspace: "/work/orbist".into(),
        at_ms: 999_999,
        pid: 4242,
    }
}

fn poll_with(
    profiles: Vec<Profile>,
    capacity: u32,
    observed_ms: u64,
    event: Option<Event>,
) -> Poll {
    Poll {
        generation: 0,
        profiles,
        observed_ms,
        capacity,
        event,
        transfer: None,
    }
}

async fn sync_work(
    coordinator: &mut Coordinator,
    home: &MemoryTransport,
    device: &mut Device,
    transport: &MemoryTransport,
    poll: Option<&Poll>,
    now: Timestamp,
) -> Result<Option<Batch>, SessionError> {
    let server = async {
        while let Ok(mut connection) = home.accept().await {
            let _ended = serve(coordinator, &mut connection, now).await;
        }
        std::future::pending().await
    };
    tokio::select! {
        biased;
        result = device.sync_work(transport, poll) => result,
        result = server => result,
    }
}

fn marker_change(key: &str, value: &str) -> Change {
    Change::Put(Record {
        scope: Scope::Engine,
        key: key.into(),
        updated_at: 1,
        value: serde_json::Value::String(value.into()),
    })
}

fn replica_link(id: &str, topology: &Topology) -> Result<Link, Box<dyn Error>> {
    let store = Store::open(&scratch(id)?)?;
    Ok(Link::new(Replica::open(id, store, topology.clone())?))
}

#[tokio::test]
async fn dispatch_poll_retry_events_and_notify_once() -> TestResult {
    let path = scratch("happy")?;
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let worker_net = network.bind(identity("worker"), address(2));
    let worker_key = worker_net.local_identity().node_key.clone();
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut coord = Coordinator::restore(
        home.local_identity().clone(),
        home.local_address(),
        Store::open(&path)?,
    )?;
    assert_eq!(coord.authority_generation(), Some(0));

    let offer = coord.issue_offer("worker", Role::Worker, LATER)?;
    device.accept_offer(offer);

    let initial = poll_with(vec![profile(&["read", "write"])], 2, u64::MAX, None);
    let batch = sync_work(
        &mut coord,
        &home,
        &mut device,
        &worker_net,
        Some(&initial),
        Timestamp(5_000),
    )
    .await?
    .ok_or("expected batch")?;
    assert_eq!(batch.generation, 0);
    assert!(batch.order.is_none());
    assert!(batch.receipt.is_none());
    assert!(batch.stops.is_empty());
    assert!(batch.transfer.is_none());

    let observed: Vec<_> = coord.worker_profiles().collect();
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].0, &worker_key);
    assert_eq!(observed[0].2, 5_000);
    assert_eq!(observed[0].3, 2);

    let id = attempt("ORB-1", "1");
    let ord = order(&worker_key, id.clone(), profile(&["read"]));
    coord.dispatch_order(ord.clone(), &[marker_change("dispatch/1", "saved")])?;
    assert!(
        coord
            .records(Scope::Engine)?
            .iter()
            .any(|record| record.key == "dispatch/1")
    );

    let first_poll = poll_with(vec![profile(&["read"])], 2, 1, None);
    let b1 = sync_work(
        &mut coord,
        &home,
        &mut device,
        &worker_net,
        Some(&first_poll),
        Timestamp(5_100),
    )
    .await?
    .ok_or("expected batch")?;
    assert_eq!(b1.order.as_ref(), Some(&ord));

    let b2 = sync_work(
        &mut coord,
        &home,
        &mut device,
        &worker_net,
        Some(&first_poll),
        Timestamp(5_200),
    )
    .await?
    .ok_or("expected batch")?;
    assert_eq!(b2.order.as_ref(), Some(&ord));

    let started = Event {
        report: Report {
            scope: scope(&worker_key, &id),
            sequence: 1,
            status: Status::Started,
            summary: "provider started".into(),
        },
        started: Some(stamp()),
        tokens: 10,
    };
    let b3 = sync_work(
        &mut coord,
        &home,
        &mut device,
        &worker_net,
        Some(&poll_with(vec![profile(&["read"])], 1, 2, Some(started))),
        Timestamp(5_300),
    )
    .await?
    .ok_or("expected batch")?;
    assert_eq!(
        b3.receipt,
        Some(Receipt {
            attempt: id.clone(),
            sequence: 1,
        })
    );
    assert!(b3.order.is_none());
    assert_eq!(
        coord.assignment(&id).map(|a| &a.state),
        Some(&AttemptState::Running)
    );

    let progress = Event {
        report: Report {
            scope: scope(&worker_key, &id),
            sequence: 2,
            status: Status::Progress,
            summary: "editing files".into(),
        },
        started: None,
        tokens: 25,
    };
    let b4 = sync_work(
        &mut coord,
        &home,
        &mut device,
        &worker_net,
        Some(&poll_with(vec![profile(&["read"])], 1, 3, Some(progress))),
        Timestamp(5_400),
    )
    .await?
    .ok_or("expected batch")?;
    assert_eq!(
        b4.receipt,
        Some(Receipt {
            attempt: id.clone(),
            sequence: 2,
        })
    );
    assert_eq!(
        coord
            .assignment(&id)
            .and_then(|a| a.progress.as_ref())
            .map(|p| p.text.as_str()),
        Some("editing files")
    );
    assert!(!coord.notify_parent(&id, &[marker_change("notify/1", "early")])?);
    assert!(
        !coord
            .records(Scope::Engine)?
            .iter()
            .any(|record| record.key == "notify/1")
    );

    let done = Event {
        report: Report {
            scope: scope(&worker_key, &id),
            sequence: 3,
            status: Status::Completed,
            summary: "all done".into(),
        },
        started: None,
        tokens: 40,
    };
    let b5 = sync_work(
        &mut coord,
        &home,
        &mut device,
        &worker_net,
        Some(&poll_with(vec![profile(&["read"])], 2, 4, Some(done))),
        Timestamp(5_500),
    )
    .await?
    .ok_or("expected batch")?;
    assert_eq!(
        b5.receipt,
        Some(Receipt {
            attempt: id.clone(),
            sequence: 3,
        })
    );
    assert_eq!(
        coord.assignment(&id).map(|a| &a.state),
        Some(&AttemptState::Completed {
            output: "all done".into(),
        })
    );

    assert!(coord.notify_parent(&id, &[marker_change("notify/1", "once")])?);
    assert!(
        coord
            .records(Scope::Engine)?
            .iter()
            .any(|record| record.key == "notify/1")
    );
    assert!(!coord.notify_parent(&id, &[marker_change("notify/2", "twice")])?);
    assert!(
        !coord
            .records(Scope::Engine)?
            .iter()
            .any(|record| record.key == "notify/2")
    );
    Ok(())
}

#[tokio::test]
async fn dispatch_refuses_role_capability_stale_profile_capacity_and_mutation() -> TestResult {
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let worker_net = network.bind(identity("worker"), address(2));
    let viewer_net = network.bind(identity("viewer"), address(3));
    let worker_key = worker_net.local_identity().node_key.clone();
    let viewer_key = viewer_net.local_identity().node_key.clone();
    let mut worker = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut viewer = Device::new(DeviceKey::generate()?, Role::Viewer);
    let mut coord = Coordinator::new(home.local_identity().clone(), home.local_address());

    worker.accept_offer(coord.issue_offer("worker", Role::Worker, LATER)?);
    viewer.accept_offer(coord.issue_offer("viewer", Role::Viewer, LATER)?);

    let viewer_poll = poll_with(vec![profile(&["read"])], 1, 100, None);
    let viewer_batch = sync_work(
        &mut coord,
        &home,
        &mut viewer,
        &viewer_net,
        Some(&viewer_poll),
        Timestamp(1_000),
    )
    .await?;
    assert!(viewer_batch.is_none());
    assert_eq!(
        coord.dispatch_order(
            order(&viewer_key, attempt("T-V", "1"), profile(&["read"])),
            &[],
        ),
        Err(Refusal::OutOfScope)
    );

    let worker_poll = poll_with(vec![profile(&["read"])], 1, u64::MAX, None);
    drop(
        sync_work(
            &mut coord,
            &home,
            &mut worker,
            &worker_net,
            Some(&worker_poll),
            Timestamp(1_000),
        )
        .await?,
    );

    assert_eq!(
        coord.dispatch_order(
            order(
                &worker_key,
                attempt("T-1", "1"),
                profile(&["read", "write"])
            ),
            &[],
        ),
        Err(Refusal::OutOfScope)
    );

    let first = order(&worker_key, attempt("T-1", "1"), profile(&["read"]));
    coord.dispatch_order(first.clone(), &[])?;
    coord.dispatch_order(first.clone(), &[])?;

    let mut mutated = first.clone();
    mutated.prompt = "different".into();
    assert_eq!(
        coord.dispatch_order(mutated, &[]),
        Err(Refusal::AttemptAlreadyAssigned)
    );

    assert_eq!(
        coord.dispatch_order(
            order(&worker_key, attempt("T-2", "1"), profile(&["read"])),
            &[],
        ),
        Err(Refusal::OutOfScope)
    );

    drop(
        sync_work(
            &mut coord,
            &home,
            &mut viewer,
            &viewer_net,
            None,
            Timestamp(20_000),
        )
        .await?,
    );
    assert_eq!(
        coord.dispatch_order(
            order(&worker_key, attempt("T-3", "1"), profile(&["read"])),
            &[],
        ),
        Err(Refusal::OutOfScope)
    );

    let changed_profile = Profile {
        revision: 99,
        ..profile(&["read"])
    };
    let batch = sync_work(
        &mut coord,
        &home,
        &mut worker,
        &worker_net,
        Some(&poll_with(vec![changed_profile], 2, 20_000, None)),
        Timestamp(20_000),
    )
    .await?
    .ok_or("expected batch")?;
    assert_eq!(batch.order.as_ref().map(|o| o.profile.revision), Some(42));

    coord.withdraw_capability(&worker_key, EXECUTION)?;
    assert_eq!(coord.worker_profiles().count(), 0);
    assert_eq!(
        coord.dispatch_order(
            order(&worker_key, attempt("T-4", "1"), profile(&["read"])),
            &[],
        ),
        Err(Refusal::OutOfScope)
    );

    coord.revoke(&worker_key)?;
    assert_eq!(
        coord.dispatch_order(
            order(&worker_key, attempt("T-5", "1"), profile(&["read"])),
            &[],
        ),
        Err(Refusal::Revoked)
    );
    Ok(())
}

#[tokio::test]
async fn event_policy_stop_sequence_duplicate_terminal_and_legacy_rejection() -> TestResult {
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let worker_net = network.bind(identity("worker"), address(2));
    let worker_key = worker_net.local_identity().node_key.clone();
    let mut worker = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut coord = Coordinator::new(home.local_identity().clone(), home.local_address());

    worker.accept_offer(coord.issue_offer("worker", Role::Worker, LATER)?);
    drop(
        sync_work(
            &mut coord,
            &home,
            &mut worker,
            &worker_net,
            Some(&poll_with(vec![profile(&["read"])], 3, 1, None)),
            Timestamp(1_000),
        )
        .await?,
    );

    let a1 = attempt("T-1", "1");
    coord.dispatch_order(order(&worker_key, a1.clone(), profile(&["read"])), &[])?;

    let bad_started = Event {
        report: Report {
            scope: scope(&worker_key, &a1),
            sequence: 1,
            status: Status::Started,
            summary: "missing stamp".into(),
        },
        started: None,
        tokens: 0,
    };
    assert!(matches!(
        sync_work(
            &mut coord,
            &home,
            &mut worker,
            &worker_net,
            Some(&poll_with(
                vec![profile(&["read"])],
                3,
                2,
                Some(bad_started)
            )),
            Timestamp(1_100),
        )
        .await,
        Err(SessionError::Refused(Refusal::OutOfScope))
    ));

    let premature_done = Event {
        report: Report {
            scope: scope(&worker_key, &a1),
            sequence: 1,
            status: Status::Completed,
            summary: "skipped start".into(),
        },
        started: None,
        tokens: 0,
    };
    assert!(matches!(
        sync_work(
            &mut coord,
            &home,
            &mut worker,
            &worker_net,
            Some(&poll_with(
                vec![profile(&["read"])],
                3,
                2,
                Some(premature_done)
            )),
            Timestamp(1_150),
        )
        .await,
        Err(SessionError::Refused(Refusal::OutOfScope))
    ));

    let unrequested_cancel = Event {
        report: Report {
            scope: scope(&worker_key, &a1),
            sequence: 1,
            status: Status::Cancelled,
            summary: "nope".into(),
        },
        started: None,
        tokens: 0,
    };
    assert!(matches!(
        sync_work(
            &mut coord,
            &home,
            &mut worker,
            &worker_net,
            Some(&poll_with(
                vec![profile(&["read"])],
                3,
                2,
                Some(unrequested_cancel)
            )),
            Timestamp(1_200),
        )
        .await,
        Err(SessionError::Refused(Refusal::OutOfScope))
    ));

    let started = Event {
        report: Report {
            scope: scope(&worker_key, &a1),
            sequence: 1,
            status: Status::Started,
            summary: "started".into(),
        },
        started: Some(stamp()),
        tokens: 1,
    };
    drop(
        sync_work(
            &mut coord,
            &home,
            &mut worker,
            &worker_net,
            Some(&poll_with(vec![profile(&["read"])], 3, 2, Some(started))),
            Timestamp(1_300),
        )
        .await?,
    );

    let done = Event {
        report: Report {
            scope: scope(&worker_key, &a1),
            sequence: 2,
            status: Status::Completed,
            summary: "finished".into(),
        },
        started: None,
        tokens: 5,
    };
    drop(
        sync_work(
            &mut coord,
            &home,
            &mut worker,
            &worker_net,
            Some(&poll_with(
                vec![profile(&["read"])],
                3,
                3,
                Some(done.clone()),
            )),
            Timestamp(1_400),
        )
        .await?,
    );

    let a2 = attempt("T-1", "2");
    coord.dispatch_order(order(&worker_key, a2.clone(), profile(&["read"])), &[])?;
    let dup_batch = sync_work(
        &mut coord,
        &home,
        &mut worker,
        &worker_net,
        Some(&poll_with(vec![profile(&["read"])], 3, 4, Some(done))),
        Timestamp(1_500),
    )
    .await?
    .ok_or("expected batch")?;
    assert_eq!(
        dup_batch.receipt,
        Some(Receipt {
            attempt: a1,
            sequence: 2,
        })
    );
    assert_eq!(dup_batch.order.as_ref().map(|o| &o.attempt), Some(&a2));

    coord.stop_order(&a2)?;
    let stopped_batch = sync_work(
        &mut coord,
        &home,
        &mut worker,
        &worker_net,
        Some(&poll_with(vec![profile(&["read"])], 3, 5, None)),
        Timestamp(1_600),
    )
    .await?
    .ok_or("expected batch")?;
    assert!(stopped_batch.order.is_none());
    assert_eq!(stopped_batch.stops, vec![a2.clone()]);

    let cancelled = Event {
        report: Report {
            scope: scope(&worker_key, &a2),
            sequence: 1,
            status: Status::Cancelled,
            summary: "stopped before launch".into(),
        },
        started: None,
        tokens: 0,
    };
    let after_cancel = sync_work(
        &mut coord,
        &home,
        &mut worker,
        &worker_net,
        Some(&poll_with(vec![profile(&["read"])], 3, 6, Some(cancelled))),
        Timestamp(1_700),
    )
    .await?
    .ok_or("expected batch")?;
    assert_eq!(
        after_cancel.receipt,
        Some(Receipt {
            attempt: a2.clone(),
            sequence: 1,
        })
    );
    assert!(after_cancel.stops.is_empty());

    let a3 = attempt("T-2", "1");
    coord.dispatch_order(order(&worker_key, a3.clone(), profile(&["read"])), &[])?;
    let direct_key = DeviceKey::generate()?;
    let direct_net = network.bind(identity("direct"), address(4));
    let mut direct_session = coord.open(direct_net.local_identity().clone())?;
    let direct_nonce = match direct_session.challenge() {
        Message::Challenge { nonce } => nonce,
        _ => return Err("missing nonce".into()),
    };
    let direct_offer = coord.issue_offer("direct", Role::Worker, LATER)?;
    let direct_proof = direct_key.prove(&orbist_protocol::Transcript {
        nonce: &direct_nonce,
        identity: direct_net.local_identity(),
        role: Role::Worker,
    })?;
    drop(coord.receive(
        &mut direct_session,
        Message::PairingAccept(orbist_protocol::PairingAccept {
            offer_id: direct_offer.offer_id,
            secret: direct_offer.secret,
            role: Role::Worker,
            advertisement: orbist_protocol::Advertisement::new(
                orbist_protocol::ProtocolVersion::CURRENT,
                &[EXECUTION],
            ),
            proof: direct_proof,
        }),
        Timestamp(1_800),
    )?);
    assert_eq!(
        coord.receive(
            &mut direct_session,
            Message::AssignmentAck {
                attempt: a3.clone(),
                accepted: true,
            },
            Timestamp(1_801),
        ),
        Err(Refusal::OutOfScope)
    );
    assert_eq!(
        coord.receive(
            &mut direct_session,
            Message::ReconcileResponse {
                reports: vec![AttemptReport {
                    attempt: a3.clone(),
                    state: Some(AttemptState::Running),
                }],
            },
            Timestamp(1_802),
        ),
        Err(Refusal::OutOfScope)
    );
    assert_eq!(
        coord.assignment(&a3).map(|a| &a.state),
        Some(&AttemptState::Pending)
    );
    Ok(())
}

#[tokio::test]
async fn failover_generation_fencing_and_worker_reconnect() -> TestResult {
    let topology = Topology {
        data_voters: ["a", "b", "c"].into_iter().map(String::from).collect(),
        witness: None,
    };
    let a_link = replica_link("a", &topology)?;
    let b_link = replica_link("b", &topology)?;
    let c_link = replica_link("c", &topology)?;

    let network = MemoryNetwork::new();
    let home_a_net = network.bind(identity("home-a"), address(1));
    let home_b_net = network.bind(identity("home-b"), address(2));
    let worker_net = network.bind(identity("worker"), address(3));
    let worker_key = worker_net.local_identity().node_key.clone();
    let mut worker = Device::new(DeviceKey::generate()?, Role::Worker);

    let mut coord_a = Coordinator::restore(
        home_a_net.local_identity().clone(),
        home_a_net.local_address(),
        Replicated::new(a_link.clone(), vec![b_link.clone(), c_link.clone()]),
    )?;
    coord_a.set_standbys(vec![HomePin {
        identity: home_b_net.local_identity().clone(),
        address: home_b_net.local_address(),
    }]);
    assert_eq!(coord_a.authority_generation(), Some(1));

    worker.accept_offer(coord_a.issue_offer("worker", Role::Worker, LATER)?);
    let poll = poll_with(vec![profile(&["read"])], 2, 1, None);
    let b1 = sync_work(
        &mut coord_a,
        &home_a_net,
        &mut worker,
        &worker_net,
        Some(&poll),
        Timestamp(1_000),
    )
    .await?
    .ok_or("expected batch")?;
    assert_eq!(b1.generation, 1);

    let id = attempt("ORB-FAIL", "1");
    coord_a.dispatch_order(order(&worker_key, id.clone(), profile(&["read"])), &[])?;
    let started = Event {
        report: Report {
            scope: scope(&worker_key, &id),
            sequence: 1,
            status: Status::Started,
            summary: "running on worker".into(),
        },
        started: Some(stamp()),
        tokens: 5,
    };
    drop(
        sync_work(
            &mut coord_a,
            &home_a_net,
            &mut worker,
            &worker_net,
            Some(&poll_with(vec![profile(&["read"])], 1, 2, Some(started))),
            Timestamp(1_100),
        )
        .await?,
    );

    let mut peers_for_b = vec![a_link.clone(), c_link.clone()];
    b_link.lock().campaign(&mut peers_for_b)?;
    assert_eq!(coord_a.authority_generation(), None);
    assert_eq!(
        coord_a.dispatch_order(
            order(&worker_key, attempt("ORB-STALE", "1"), profile(&["read"])),
            &[],
        ),
        Err(Refusal::StaleGeneration)
    );
    assert_eq!(coord_a.stop_order(&id), Err(Refusal::StaleGeneration));
    assert_eq!(
        coord_a.notify_parent(&id, &[]),
        Err(Refusal::StaleGeneration)
    );

    let mut coord_b = Coordinator::restore(
        home_b_net.local_identity().clone(),
        home_b_net.local_address(),
        Replicated::new(b_link.clone(), vec![a_link.clone(), c_link.clone()]),
    )?;
    assert_eq!(coord_b.authority_generation(), Some(2));

    let done = Event {
        report: Report {
            scope: scope(&worker_key, &id),
            sequence: 2,
            status: Status::Completed,
            summary: "done after failover".into(),
        },
        started: None,
        tokens: 12,
    };
    let done_poll = poll_with(vec![profile(&["read"])], 2, 3, Some(done));
    let server = async {
        let mut running = true;
        while running {
            tokio::select! {
                res = home_a_net.accept() => match res {
                    Ok(mut conn) => {
                        let _ended = serve(&mut coord_a, &mut conn, Timestamp(1_200)).await;
                    }
                    Err(_) => running = false,
                },
                res = home_b_net.accept() => match res {
                    Ok(mut conn) => {
                        let _ended = serve(&mut coord_b, &mut conn, Timestamp(1_200)).await;
                    }
                    Err(_) => running = false,
                },
            }
        }
        std::future::pending().await
    };
    let reply = tokio::select! {
        biased;
        result = worker.sync_work(&worker_net, Some(&done_poll)) => result,
        result = server => result,
    }?
    .ok_or("expected batch from successor")?;
    assert_eq!(reply.generation, 2);
    assert_eq!(
        reply.receipt,
        Some(Receipt {
            attempt: id.clone(),
            sequence: 2,
        })
    );
    assert_eq!(
        coord_b.assignment(&id).map(|a| &a.state),
        Some(&AttemptState::Completed {
            output: "done after failover".into(),
        })
    );
    Ok(())
}

#[tokio::test]
async fn pending_orders_stops_events_and_notify_survive_restart() -> TestResult {
    let path = scratch("restart")?;
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let worker_net = network.bind(identity("worker"), address(2));
    let worker_key = worker_net.local_identity().node_key.clone();
    let mut worker = Device::new(DeviceKey::generate()?, Role::Worker);

    let pending_id = attempt("R-1", "1");
    let stopped_id = attempt("R-2", "1");
    let done_id = attempt("R-3", "1");
    let pending_order = order(&worker_key, pending_id.clone(), profile(&["read"]));
    let done_event = Event {
        report: Report {
            scope: scope(&worker_key, &done_id),
            sequence: 2,
            status: Status::Completed,
            summary: "saved result".into(),
        },
        started: None,
        tokens: 8,
    };

    {
        let mut before = Coordinator::restore(
            home.local_identity().clone(),
            home.local_address(),
            Store::open(&path)?,
        )?;
        worker.accept_offer(before.issue_offer("worker", Role::Worker, LATER)?);
        drop(
            sync_work(
                &mut before,
                &home,
                &mut worker,
                &worker_net,
                Some(&poll_with(vec![profile(&["read"])], 4, 1, None)),
                Timestamp(1_000),
            )
            .await?,
        );

        before.dispatch_order(pending_order.clone(), &[])?;
        before.dispatch_order(
            order(&worker_key, stopped_id.clone(), profile(&["read"])),
            &[],
        )?;
        before.stop_order(&stopped_id)?;
        before.dispatch_order(order(&worker_key, done_id.clone(), profile(&["read"])), &[])?;

        let started = Event {
            report: Report {
                scope: scope(&worker_key, &done_id),
                sequence: 1,
                status: Status::Started,
                summary: "started".into(),
            },
            started: Some(stamp()),
            tokens: 2,
        };
        drop(
            sync_work(
                &mut before,
                &home,
                &mut worker,
                &worker_net,
                Some(&poll_with(vec![profile(&["read"])], 4, 2, Some(started))),
                Timestamp(1_100),
            )
            .await?,
        );
        drop(
            sync_work(
                &mut before,
                &home,
                &mut worker,
                &worker_net,
                Some(&poll_with(
                    vec![profile(&["read"])],
                    4,
                    3,
                    Some(done_event.clone()),
                )),
                Timestamp(1_200),
            )
            .await?,
        );
        assert!(before.notify_parent(&done_id, &[])?);
    }

    let mut after = Coordinator::restore(
        home.local_identity().clone(),
        home.local_address(),
        Store::open(&path)?,
    )?;
    assert!(!after.notify_parent(&done_id, &[])?);

    let batch = sync_work(
        &mut after,
        &home,
        &mut worker,
        &worker_net,
        Some(&poll_with(vec![profile(&["read"])], 4, 4, Some(done_event))),
        Timestamp(2_000),
    )
    .await?
    .ok_or("expected batch after restart")?;
    assert_eq!(
        batch.receipt,
        Some(Receipt {
            attempt: done_id,
            sequence: 2,
        })
    );
    assert_eq!(batch.order, Some(pending_order));
    assert_eq!(batch.stops, vec![stopped_id]);
    Ok(())
}
