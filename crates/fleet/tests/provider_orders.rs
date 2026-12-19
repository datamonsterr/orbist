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
        limits: None,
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

fn make_event(
    worker: &NodeKey,
    id: &AttemptRef,
    sequence: u64,
    status: Status,
    summary: &str,
    started: Option<Started>,
    tokens: u64,
) -> Event {
    Event {
        report: Report {
            scope: scope(worker, id),
            sequence,
            status,
            summary: summary.into(),
        },
        started,
        tokens,
    }
}

struct FleetLink<'a> {
    coord: &'a mut Coordinator,
    home: &'a MemoryTransport,
    device: &'a mut Device,
    worker: &'a MemoryTransport,
}

impl FleetLink<'_> {
    async fn poll(
        &mut self,
        capacity: u32,
        event: Option<Event>,
        now: u64,
    ) -> Result<Batch, Box<dyn Error>> {
        let mut poll = poll_with(vec![profile(&["read"])], capacity, now, event);
        poll.generation = self.device.authenticated_generation().unwrap_or_default();
        sync_work(
            self.coord,
            self.home,
            self.device,
            self.worker,
            Some(&poll),
            Timestamp(now),
        )
        .await?
        .ok_or_else(|| "expected batch".into())
    }
}

async fn verify_happy_events_and_notify(
    link: &mut FleetLink<'_>,
    worker_key: &NodeKey,
    id: &AttemptRef,
) -> TestResult {
    let progress = make_event(
        worker_key,
        id,
        2,
        Status::Progress,
        "editing files",
        None,
        25,
    );
    let b4 = link.poll(1, Some(progress), 5_400).await?;
    assert_eq!(
        b4.receipt,
        Some(Receipt {
            attempt: id.clone(),
            sequence: 2
        })
    );
    assert_eq!(
        link.coord
            .assignment(id)
            .and_then(|a| a.progress.as_ref())
            .map(|p| p.text.as_str()),
        Some("editing files")
    );
    assert!(
        !link
            .coord
            .notify_parent(id, &[marker_change("notify/1", "early")])?
    );
    assert!(
        !link
            .coord
            .records(Scope::Engine)?
            .iter()
            .any(|r| r.key == "notify/1")
    );

    let done = make_event(worker_key, id, 3, Status::Completed, "all done", None, 40);
    let b5 = link.poll(2, Some(done), 5_500).await?;
    assert_eq!(
        b5.receipt,
        Some(Receipt {
            attempt: id.clone(),
            sequence: 3
        })
    );
    assert_eq!(
        link.coord.assignment(id).map(|a| &a.state),
        Some(&AttemptState::Completed {
            output: "all done".into()
        })
    );
    assert!(
        link.coord
            .notify_parent(id, &[marker_change("notify/1", "once")])?
    );
    assert!(
        link.coord
            .records(Scope::Engine)?
            .iter()
            .any(|record| record.key == "notify/1")
    );
    assert!(
        !link
            .coord
            .notify_parent(id, &[marker_change("notify/2", "twice")])?
    );
    assert!(
        !link
            .coord
            .records(Scope::Engine)?
            .iter()
            .any(|record| record.key == "notify/2")
    );
    Ok(())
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
    assert_eq!(batch.stops, [] as [AttemptRef; 0]);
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
            .any(|r| r.key == "dispatch/1")
    );

    let mut link = FleetLink {
        coord: &mut coord,
        home: &home,
        device: &mut device,
        worker: &worker_net,
    };
    assert_eq!(link.poll(2, None, 5_100).await?.order.as_ref(), Some(&ord));
    assert_eq!(link.poll(2, None, 5_200).await?.order.as_ref(), Some(&ord));

    let started = make_event(
        &worker_key,
        &id,
        1,
        Status::Started,
        "provider started",
        Some(stamp()),
        10,
    );
    let b3 = link.poll(1, Some(started), 5_300).await?;
    assert_eq!(
        b3.receipt,
        Some(Receipt {
            attempt: id.clone(),
            sequence: 1
        })
    );
    assert!(b3.order.is_none());
    assert_eq!(
        link.coord.assignment(&id).map(|a| &a.state),
        Some(&AttemptState::Running)
    );
    verify_happy_events_and_notify(&mut link, &worker_key, &id).await
}

fn verify_withdraw_and_revoke(coord: &mut Coordinator, worker_key: &NodeKey) -> TestResult {
    coord.withdraw_capability(worker_key, EXECUTION)?;
    assert_eq!(coord.worker_profiles().count(), 0);
    assert_eq!(
        coord.dispatch_order(
            order(worker_key, attempt("T-4", "1"), profile(&["read"])),
            &[]
        ),
        Err(Refusal::OutOfScope)
    );
    coord.revoke(worker_key)?;
    assert_eq!(
        coord.dispatch_order(
            order(worker_key, attempt("T-5", "1"), profile(&["read"])),
            &[]
        ),
        Err(Refusal::Revoked)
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
    let mut viewer = Device::new(DeviceKey::generate()?, Role::Phone);
    let mut coord = Coordinator::new(home.local_identity().clone(), home.local_address());

    worker.accept_offer(coord.issue_offer("worker", Role::Worker, LATER)?);
    viewer.accept_offer(coord.issue_offer("viewer", Role::Phone, LATER)?);

    let viewer_poll = poll_with(vec![profile(&["read"])], 1, 100, None);
    assert!(
        sync_work(
            &mut coord,
            &home,
            &mut viewer,
            &viewer_net,
            Some(&viewer_poll),
            Timestamp(1_000)
        )
        .await?
        .is_none()
    );
    assert_eq!(
        coord.dispatch_order(
            order(&viewer_key, attempt("T-V", "1"), profile(&["read"])),
            &[]
        ),
        Err(Refusal::OutOfScope)
    );

    let _ = FleetLink {
        coord: &mut coord,
        home: &home,
        device: &mut worker,
        worker: &worker_net,
    }
    .poll(1, None, 1_000)
    .await?;
    assert_eq!(
        coord.dispatch_order(
            order(
                &worker_key,
                attempt("T-1", "1"),
                profile(&["read", "write"])
            ),
            &[]
        ),
        Err(Refusal::OutOfScope)
    );

    let first = order(&worker_key, attempt("T-1", "1"), profile(&["read"]));
    coord.dispatch_order(first.clone(), &[])?;
    coord.dispatch_order(first.clone(), &[])?;

    let mut mutated = first;
    mutated.prompt = "different".into();
    assert_eq!(
        coord.dispatch_order(mutated, &[]),
        Err(Refusal::AttemptAlreadyAssigned)
    );
    assert_eq!(
        coord.dispatch_order(
            order(&worker_key, attempt("T-2", "1"), profile(&["read"])),
            &[]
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
            &[]
        ),
        Err(Refusal::OutOfScope)
    );

    let changed = Profile {
        revision: 99,
        ..profile(&["read"])
    };
    let batch = sync_work(
        &mut coord,
        &home,
        &mut worker,
        &worker_net,
        Some(&poll_with(vec![changed], 2, 20_000, None)),
        Timestamp(20_000),
    )
    .await?
    .ok_or("expected batch")?;
    assert_eq!(batch.order.as_ref().map(|o| o.profile.revision), Some(42));
    verify_withdraw_and_revoke(&mut coord, &worker_key)
}

fn verify_legacy_rejection(
    coord: &mut Coordinator,
    network: &MemoryNetwork,
    worker_key: &NodeKey,
) -> TestResult {
    let a3 = attempt("T-2", "1");
    coord.dispatch_order(order(worker_key, a3.clone(), profile(&["read"])), &[])?;
    let direct_key = DeviceKey::generate()?;
    let direct_net = network.bind(identity("direct"), address(4));
    let mut direct_session = coord.open(direct_net.local_identity().clone())?;
    let Message::Challenge {
        nonce: direct_nonce,
    } = direct_session.challenge()
    else {
        return Err("missing nonce".into());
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
                accepted: true
            },
            Timestamp(1_801)
        ),
        Err(Refusal::OutOfScope)
    );
    assert_eq!(
        coord.receive(
            &mut direct_session,
            Message::ReconcileResponse {
                reports: vec![AttemptReport {
                    attempt: a3.clone(),
                    state: Some(AttemptState::Running)
                }]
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
async fn event_policy_stop_sequence_duplicate_terminal_and_legacy_rejection() -> TestResult {
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let worker_net = network.bind(identity("worker"), address(2));
    let worker_key = worker_net.local_identity().node_key.clone();
    let mut worker = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut coord = Coordinator::new(home.local_identity().clone(), home.local_address());

    worker.accept_offer(coord.issue_offer("worker", Role::Worker, LATER)?);
    let mut link = FleetLink {
        coord: &mut coord,
        home: &home,
        device: &mut worker,
        worker: &worker_net,
    };
    let _ = link.poll(3, None, 1_000).await?;

    let a1 = attempt("T-1", "1");
    link.coord
        .dispatch_order(order(&worker_key, a1.clone(), profile(&["read"])), &[])?;

    for (status, summary, now) in [
        (Status::Started, "missing stamp", 1_100),
        (Status::Completed, "skipped start", 1_150),
        (Status::Cancelled, "nope", 1_200),
    ] {
        let bad = make_event(&worker_key, &a1, 1, status, summary, None, 0);
        let poll = poll_with(vec![profile(&["read"])], 3, 2, Some(bad));
        assert!(matches!(
            sync_work(
                link.coord,
                link.home,
                link.device,
                link.worker,
                Some(&poll),
                Timestamp(now)
            )
            .await,
            Err(SessionError::Refused {
                reason: Refusal::OutOfScope,
                ..
            })
        ));
    }

    let started = make_event(
        &worker_key,
        &a1,
        1,
        Status::Started,
        "started",
        Some(stamp()),
        1,
    );
    let _ = link.poll(3, Some(started), 1_300).await?;
    let done = make_event(&worker_key, &a1, 2, Status::Completed, "finished", None, 5);
    let _ = link.poll(3, Some(done.clone()), 1_400).await?;

    let a2 = attempt("T-1", "2");
    link.coord
        .dispatch_order(order(&worker_key, a2.clone(), profile(&["read"])), &[])?;
    let dup_batch = link.poll(3, Some(done), 1_500).await?;
    assert_eq!(
        dup_batch.receipt,
        Some(Receipt {
            attempt: a1,
            sequence: 2
        })
    );
    assert_eq!(dup_batch.order.as_ref().map(|o| &o.attempt), Some(&a2));

    link.coord.stop_order(&a2)?;
    let stopped_batch = link.poll(3, None, 1_600).await?;
    assert!(stopped_batch.order.is_none());
    assert_eq!(stopped_batch.stops, vec![a2.clone()]);

    let cancelled = make_event(
        &worker_key,
        &a2,
        1,
        Status::Cancelled,
        "stopped before launch",
        None,
        0,
    );
    let after_cancel = link.poll(3, Some(cancelled), 1_700).await?;
    assert_eq!(
        after_cancel.receipt,
        Some(Receipt {
            attempt: a2,
            sequence: 1
        })
    );
    assert_eq!(after_cancel.stops, [] as [AttemptRef; 0]);

    verify_legacy_rejection(link.coord, &network, &worker_key)
}

async fn sync_dual_homes(
    coord_a: &mut Coordinator,
    primary_net: &MemoryTransport,
    coord_b: &mut Coordinator,
    standby_net: &MemoryTransport,
    worker: &mut Device,
    worker_net: &MemoryTransport,
    poll: &Poll,
) -> Result<Batch, Box<dyn Error>> {
    let server = async {
        let mut running = true;
        while running {
            tokio::select! {
                res = primary_net.accept() => match res {
                    Ok(mut conn) => { let _ended = serve(coord_a, &mut conn, Timestamp(1_200)).await; }
                    Err(_) => running = false,
                },
                res = standby_net.accept() => match res {
                    Ok(mut conn) => { let _ended = serve(coord_b, &mut conn, Timestamp(1_200)).await; }
                    Err(_) => running = false,
                },
            }
        }
        std::future::pending().await
    };
    let reply = tokio::select! {
        biased;
        result = worker.sync_work(worker_net, Some(poll)) => result,
        result = server => result,
    }?
    .ok_or("expected batch from successor")?;
    Ok(reply)
}

fn verify_fenced_primary(coord: &mut Coordinator, worker: &NodeKey, id: &AttemptRef) {
    assert_eq!(coord.authority_generation(), None);
    assert_eq!(
        coord.dispatch_order(
            order(worker, attempt("ORB-STALE", "1"), profile(&["read"])),
            &[]
        ),
        Err(Refusal::StaleGeneration)
    );
    assert_eq!(coord.stop_order(id), Err(Refusal::StaleGeneration));
    assert_eq!(coord.notify_parent(id, &[]), Err(Refusal::StaleGeneration));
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
    let primary_net = network.bind(identity("home-a"), address(1));
    let standby_net = network.bind(identity("home-b"), address(2));
    let worker_net = network.bind(identity("worker"), address(3));
    let worker_key = worker_net.local_identity().node_key.clone();
    let mut worker = Device::new(DeviceKey::generate()?, Role::Worker);

    let mut coord_a = Coordinator::restore(
        primary_net.local_identity().clone(),
        primary_net.local_address(),
        Replicated::new(a_link.clone(), vec![b_link.clone(), c_link.clone()]),
    )?;
    coord_a.set_standbys(vec![HomePin {
        identity: standby_net.local_identity().clone(),
        address: standby_net.local_address(),
    }]);
    assert_eq!(coord_a.authority_generation(), Some(1));

    worker.accept_offer(coord_a.issue_offer("worker", Role::Worker, LATER)?);
    let mut link = FleetLink {
        coord: &mut coord_a,
        home: &primary_net,
        device: &mut worker,
        worker: &worker_net,
    };
    assert_eq!(link.poll(2, None, 1_000).await?.generation, 1);

    let id = attempt("ORB-FAIL", "1");
    link.coord
        .dispatch_order(order(&worker_key, id.clone(), profile(&["read"])), &[])?;
    let started = make_event(
        &worker_key,
        &id,
        1,
        Status::Started,
        "running on worker",
        Some(stamp()),
        5,
    );
    let _ = link.poll(1, Some(started), 1_100).await?;

    let mut peers_for_b = vec![a_link.clone(), c_link.clone()];
    b_link.lock().campaign(&mut peers_for_b)?;
    verify_fenced_primary(&mut coord_a, &worker_key, &id);

    let mut coord_b = Coordinator::restore(
        standby_net.local_identity().clone(),
        standby_net.local_address(),
        Replicated::new(b_link.clone(), vec![a_link.clone(), c_link.clone()]),
    )?;
    assert_eq!(coord_b.authority_generation(), Some(2));

    let done = make_event(
        &worker_key,
        &id,
        2,
        Status::Completed,
        "done after failover",
        None,
        12,
    );
    let mut done_poll = poll_with(vec![profile(&["read"])], 2, 3, Some(done));
    for generation in [1, 2] {
        done_poll.generation = generation;
        let reply = sync_dual_homes(
            &mut coord_a,
            &primary_net,
            &mut coord_b,
            &standby_net,
            &mut worker,
            &worker_net,
            &done_poll,
        )
        .await?;
        assert_eq!(reply.generation, 2);
        if generation == 1 {
            assert!(reply.receipt.is_none());
            assert_eq!(
                coord_b.assignment(&id).map(|a| &a.state),
                Some(&AttemptState::Running)
            );
        } else {
            assert_eq!(
                reply.receipt,
                Some(Receipt {
                    attempt: id.clone(),
                    sequence: 2
                })
            );
        }
    }
    assert_eq!(
        coord_b.assignment(&id).map(|a| &a.state),
        Some(&AttemptState::Completed {
            output: "done after failover".into()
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
    let done_event = make_event(
        &worker_key,
        &done_id,
        2,
        Status::Completed,
        "saved result",
        None,
        8,
    );

    {
        let mut before = Coordinator::restore(
            home.local_identity().clone(),
            home.local_address(),
            Store::open(&path)?,
        )?;
        worker.accept_offer(before.issue_offer("worker", Role::Worker, LATER)?);
        let mut link = FleetLink {
            coord: &mut before,
            home: &home,
            device: &mut worker,
            worker: &worker_net,
        };
        let _ = link.poll(4, None, 1_000).await?;

        link.coord.dispatch_order(pending_order.clone(), &[])?;
        link.coord.dispatch_order(
            order(&worker_key, stopped_id.clone(), profile(&["read"])),
            &[],
        )?;
        link.coord.stop_order(&stopped_id)?;
        link.coord
            .dispatch_order(order(&worker_key, done_id.clone(), profile(&["read"])), &[])?;

        let started = make_event(
            &worker_key,
            &done_id,
            1,
            Status::Started,
            "started",
            Some(stamp()),
            2,
        );
        let _ = link.poll(4, Some(started), 1_100).await?;
        let _ = link.poll(4, Some(done_event.clone()), 1_200).await?;
        assert!(link.coord.notify_parent(&done_id, &[])?);
    }

    let mut after = Coordinator::restore(
        home.local_identity().clone(),
        home.local_address(),
        Store::open(&path)?,
    )?;
    assert!(!after.notify_parent(&done_id, &[])?);

    let mut link = FleetLink {
        coord: &mut after,
        home: &home,
        device: &mut worker,
        worker: &worker_net,
    };
    let batch = link.poll(4, Some(done_event), 2_000).await?;
    assert_eq!(
        batch.receipt,
        Some(Receipt {
            attempt: done_id,
            sequence: 2
        })
    );
    assert_eq!(batch.order, Some(pending_order));
    assert_eq!(batch.stops, vec![stopped_id]);
    Ok(())
}

#[test]
fn a_spent_launch_cannot_be_renewed_by_redelivery() -> TestResult {
    let mut store = Store::open(&scratch("spent")?)?;
    orbist_fleet::reserve_launch(&mut store, "task/run", "digest", 100)?;
    let change = orbist_fleet::spending(&store, "task/run", "digest", 101)?;
    store.apply(&[change])?;
    orbist_fleet::reserve_launch(&mut store, "task/run", "digest", 102)?;
    assert!(matches!(
        orbist_fleet::spending(&store, "task/run", "digest", 102),
        Err(orbist_fleet::OrderError::Spent)
    ));
    Ok(())
}

#[tokio::test]
async fn a_repaired_phone_cannot_send_its_old_queued_order() -> TestResult {
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let worker = network.bind(identity("worker"), address(2));
    let mut coord = Coordinator::restore(
        home.local_identity().clone(),
        home.local_address(),
        Store::open(&scratch("repaired")?)?,
    )?;
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    device.accept_offer(coord.issue_offer("worker", Role::Worker, LATER)?);
    let mut link = FleetLink {
        coord: &mut coord,
        home: &home,
        device: &mut device,
        worker: &worker,
    };
    link.poll(1, None, 1000).await?;
    let id = attempt("queued", "1");
    let pairing = |key, grant: &str| {
        Change::Put(Record {
            scope: Scope::Engine,
            key,
            updated_at: 0,
            value: serde_json::json!({"pin":"abc", "node":"phone", "grant":grant}),
        })
    };
    link.coord.commit_with(
        None,
        &[
            pairing(Coordinator::caller_key("queued"), "initial"),
            pairing("phone/device/abc".into(), "initial"),
        ],
    )?;
    link.coord.dispatch_order(
        order(
            &worker.local_identity().node_key,
            id.clone(),
            profile(&["read"]),
        ),
        &[],
    )?;
    link.coord
        .commit_with(None, &[pairing("phone/device/abc".into(), "new")])?;
    assert_eq!(link.coord.check_caller("queued"), Err(Refusal::Revoked));
    let batch = link.poll(1, None, 1010).await?;
    assert!(batch.order.is_none() && batch.stops.is_empty());
    assert_eq!(
        link.coord
            .assignment(&id)
            .ok_or("missing assignment")?
            .state,
        AttemptState::Failed {
            reason: "caller revoked".into()
        }
    );
    Ok(())
}
