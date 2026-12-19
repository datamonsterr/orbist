use std::{error::Error, fs, net::SocketAddr, path::Path, process::Command};

use orbist_domain::{
    projects::{NavigationTarget, ProjectId},
    tasks::{AttemptId, AttemptRef, TaskId},
};
use orbist_engine::{
    desktop::{self, RunState, Setup},
    execution::Programs,
    personal_cloud, work,
};
use orbist_fleet::{Coordinator, Device, SessionError, serve};
use orbist_net::{MemoryNetwork, MemoryTransport, Transport};
use orbist_protocol::{
    Capture, Command as WorkCommand, DeviceKey, NodeKey, PeerIdentity, RequestId, Role, TailnetId,
    Timestamp,
    fleet::{Action, Participation, Placement},
    workload::{Batch, Event, Order, Poll, Profile, Started},
};
use orbist_remote::control::{Report, RunScope, Status};
use orbist_remote::launch::{
    AdmitDecision::{Admitted, Answer},
    FencedRefusal, Outcome,
    TargetAnswer::Settled,
};
use orbist_store::{Scope, Store};

type TestResult = Result<(), Box<dyn Error>>;

const LATER: Timestamp = Timestamp(10_000_000);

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

fn init_git_repo(dir: &Path) -> Result<String, Box<dyn Error>> {
    fs::create_dir_all(dir)?;
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()?;
    assert!(status.success());
    let status = Command::new("git")
        .args([
            "remote",
            "add",
            "origin",
            "https://example.com/acme/app.git",
        ])
        .current_dir(dir)
        .status()?;
    assert!(status.success());
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-q",
            "-m",
            "init",
        ])
        .current_dir(dir)
        .status()?;
    assert!(status.success());
    Ok(work::repository_identity(dir)?)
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

async fn poll_worker(
    coord: &mut Coordinator,
    home_net: &MemoryTransport,
    device: &mut Device,
    worker_net: &MemoryTransport,
    poll: &Poll,
    now_ms: u64,
) -> Result<Batch, Box<dyn Error>> {
    sync_work(
        coord,
        home_net,
        device,
        worker_net,
        Some(poll),
        Timestamp(now_ms),
    )
    .await?
    .ok_or_else(|| "expected batch".into())
}

fn started_stamp(repo_path: &Path) -> Started {
    Started {
        machine: "worker-b".into(),
        driver: "claude".into(),
        version: Some("1.0.0".into()),
        model: Some("sonnet".into()),
        options: vec![],
        masked_account: "acct-***1".into(),
        permission: "workspace".into(),
        revision: 1,
        workspace: repo_path.display().to_string(),
        at_ms: 6_000,
        pid: 4242,
    }
}

fn make_event(
    order: &Order,
    sequence: u64,
    status: Status,
    summary: &str,
    started: Option<Started>,
    tokens: u64,
) -> Event {
    Event {
        report: Report {
            scope: RunScope {
                origin: order.origin.clone(),
                task: order.attempt.task_id.0.clone(),
                run: order.attempt.attempt_id.0.clone(),
                worker: order.worker.0.clone(),
            },
            sequence,
            status,
            summary: summary.into(),
        },
        started,
        tokens,
    }
}

fn profile_for(project: u64, repository: &str) -> Profile {
    Profile {
        project,
        repository: repository.to_owned(),
        revision: 1,
        driver: "claude".into(),
        account: "acct-1".into(),
        grants: vec!["read".into()],
    }
}

fn setup_empty<'a>(data: &'a Path, programs: &'a Programs) -> Setup<'a> {
    Setup { data, programs }
}

fn register_git_project(
    coord: &mut Coordinator,
    folder: &Path,
) -> Result<(ProjectId, String), Box<dyn Error>> {
    let repo = init_git_repo(folder)?;
    let id = work::register(coord, folder, &[folder.to_path_buf()])?;
    work::create_project(coord, id, "app")?;
    Ok((id, repo))
}

fn submit_task(
    coord: &mut Coordinator,
    project: ProjectId,
    request_id: &str,
    prompt: &str,
) -> Result<TaskId, Box<dyn Error>> {
    let receipt = work::submit(
        coord,
        "captain",
        &WorkCommand::Ask {
            request: RequestId(request_id.to_owned()),
            target: NavigationTarget::Project(project),
            capture: Capture::Typed(prompt.to_owned()),
        },
    )?
    .ok_or("expected receipt")?;
    Ok(receipt.task)
}

#[tokio::test]
async fn remote_dispatch_projects_states_and_keeps_non_git_local() -> TestResult {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("orbist.redb");
    let repo_dir = dir.path().join("git-proj");
    let plain_dir = dir.path().join("plain-proj");
    fs::create_dir_all(&plain_dir)?;

    let network = MemoryNetwork::new();
    let home_net = network.bind(identity("home"), address(1));
    let worker_net = network.bind(identity("worker-b"), address(2));
    let worker_key = worker_net.local_identity().node_key.clone();
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut coord = Coordinator::restore(
        home_net.local_identity().clone(),
        home_net.local_address(),
        Store::open(&db)?,
    )?;

    let (git_id, repo) = register_git_project(&mut coord, &repo_dir)?;
    let plain_id = work::register(&mut coord, &plain_dir, &[])?;
    device.accept_offer(coord.issue_offer("worker-b", Role::Worker, LATER)?);

    let prof = vec![profile_for(git_id.0, &repo)];
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 2, 5_000, None),
        5_000,
    )
    .await?;
    assert!(
        desktop::fleet::set_placement(&mut coord, plain_id, &Placement::Worker(worker_key), 5_000)
            .is_err()
    );

    let task = submit_task(&mut coord, git_id, "req-1", "build")?;
    desktop::queue_run(&mut coord, &task.0)?;

    let programs = Programs::none();
    let local_orders = desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?;
    assert!(local_orders.is_empty());

    let run = desktop::runs(&coord)?
        .into_iter()
        .find(|r| r.task == task.0)
        .ok_or("missing projected run")?;
    assert_eq!(run.state, RunState::Waiting);
    assert!(run.detail.contains("Assigned"));
    assert_eq!(
        desktop::fleet::view(&coord, 5_000)?.workers[0].free_slots,
        1
    );

    let batch = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 2, 6_000, None),
        6_000,
    )
    .await?;
    let order = batch.order.ok_or("expected dispatched order")?;
    assert_eq!(order.attempt.task_id, task);

    let start_event = make_event(
        &order,
        1,
        Status::Started,
        "running tests",
        Some(started_stamp(&repo_dir)),
        0,
    );
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof, 1, 6_500, Some(start_event)),
        6_500,
    )
    .await?;

    let run = desktop::runs(&coord)?
        .into_iter()
        .find(|r| r.task == task.0)
        .ok_or("missing started run")?;
    assert_eq!(run.state, RunState::Working);
    assert!(run.detail.contains("Provider started"));
    assert_eq!(
        desktop::fleet::view(&coord, 6_500)?.workers[0].free_slots,
        1
    );
    assert_eq!(run.provider, "claude");
    assert_eq!(run.account, "acct-***1");
    Ok(())
}

#[tokio::test]
async fn stale_worker_observation_refused() -> TestResult {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("orbist.redb");
    let repo_dir = dir.path().join("git-proj");

    let network = MemoryNetwork::new();
    let home_net = network.bind(identity("home"), address(1));
    let worker_net = network.bind(identity("worker-stale"), address(2));
    let peer_net = network.bind(identity("peer-clock"), address(3));
    let worker_key = worker_net.local_identity().node_key.clone();
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut peer = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut coord = Coordinator::restore(
        home_net.local_identity().clone(),
        home_net.local_address(),
        Store::open(&db)?,
    )?;

    let (git_id, repo) = register_git_project(&mut coord, &repo_dir)?;
    device.accept_offer(coord.issue_offer("worker-stale", Role::Worker, LATER)?);
    peer.accept_offer(coord.issue_offer("peer-clock", Role::Worker, LATER)?);

    let prof = vec![profile_for(git_id.0, &repo)];
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof, 2, 5_000, None),
        5_000,
    )
    .await?;
    assert!(
        desktop::fleet::set_placement(&mut coord, git_id, &Placement::Worker(worker_key), 50_000)
            .is_err()
    );

    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut peer,
        &peer_net,
        &poll_with(vec![], 0, 50_000, None),
        50_000,
    )
    .await?;

    let task = submit_task(&mut coord, git_id, "req-stale", "check")?;
    desktop::queue_run(&mut coord, &task.0)?;

    let programs = Programs::none();
    let orders = desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?;
    assert!(orders.is_empty());
    assert!(coord.assignments().next().is_none());
    let run = desktop::runs(&coord)?
        .into_iter()
        .find(|r| r.task == task.0)
        .ok_or("missing held run")?;
    assert_eq!(run.state, RunState::Waiting);
    assert!(run.detail.contains("No eligible worker"));
    Ok(())
}

#[tokio::test]
async fn stop_requested_until_confirmed() -> TestResult {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("orbist.redb");
    let repo_dir = dir.path().join("git-proj");

    let network = MemoryNetwork::new();
    let home_net = network.bind(identity("home"), address(1));
    let worker_net = network.bind(identity("worker-stop"), address(2));
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut coord = Coordinator::restore(
        home_net.local_identity().clone(),
        home_net.local_address(),
        Store::open(&db)?,
    )?;

    let (git_id, repo) = register_git_project(&mut coord, &repo_dir)?;
    device.accept_offer(coord.issue_offer("worker-stop", Role::Worker, LATER)?);

    let prof = vec![profile_for(git_id.0, &repo)];
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 2, 5_000, None),
        5_000,
    )
    .await?;

    let task = submit_task(&mut coord, git_id, "req-stop", "long")?;
    desktop::queue_run(&mut coord, &task.0)?;

    let programs = Programs::none();
    let _ = desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?;
    let batch = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 2, 6_000, None),
        6_000,
    )
    .await?;
    let order = batch.order.ok_or("expected order")?;

    let start_event = make_event(
        &order,
        1,
        Status::Started,
        "working",
        Some(started_stamp(&repo_dir)),
        0,
    );
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 1, 6_500, Some(start_event)),
        6_500,
    )
    .await?;

    desktop::fleet::stop(&mut coord, &order.attempt, false).map_err(std::io::Error::other)?;
    let run = desktop::runs(&coord)?
        .into_iter()
        .find(|r| r.task == task.0)
        .ok_or("missing stopping run")?;
    assert_eq!(run.state, RunState::Working);
    assert!(run.detail.contains("Stop requested"));

    let stop_batch = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 1, 7_000, None),
        7_000,
    )
    .await?;
    assert_eq!(stop_batch.stops, vec![order.attempt.clone()]);

    let cancelled_event = make_event(&order, 2, Status::Cancelled, "stopped cleanly", None, 0);
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof, 2, 7_500, Some(cancelled_event)),
        7_500,
    )
    .await?;

    let _ = desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?;
    let run = desktop::runs(&coord)?
        .into_iter()
        .find(|r| r.task == task.0)
        .ok_or("missing stopped run")?;
    assert_eq!(run.state, RunState::Failed);
    assert!(run.detail.contains("Stopped"));
    Ok(())
}

fn count_inbox(coord: &Coordinator, parent: &TaskId) -> Result<usize, Box<dyn Error>> {
    let prefix = format!("inbox/{}/", parent.0);
    Ok(coord
        .records(Scope::Engine)?
        .into_iter()
        .filter(|r| r.key.starts_with(&prefix))
        .count())
}

fn verify_delivered_once(
    home_net: &MemoryTransport,
    db: &Path,
    data: &Path,
    parent: &TaskId,
    child: &TaskId,
) -> TestResult {
    let programs = Programs::none();
    let prefix = format!("desktop/wake/{}/{}/", parent.0.len(), parent.0);
    let mut wakes = 0;
    for first_delivery in [true, false] {
        let mut restarted = Coordinator::restore(
            home_net.local_identity().clone(),
            home_net.local_address(),
            Store::open(db)?,
        )?;
        let mut trace = orbist_trace::subscribe();
        let _ = desktop::prepare_runs(&mut restarted, setup_empty(data, &programs))?;
        assert_eq!(
            std::iter::from_fn(|| trace.try_recv().ok())
                .any(|event| event["event"] == "fleet.reconciled"),
            first_delivery
        );
        assert_eq!(count_inbox(&restarted, parent)?, 1);
        for record in restarted.records(Scope::Engine)? {
            if record.key.starts_with(&prefix) {
                assert_eq!(record.key, format!("{prefix}{}/1", child.0));
                assert!(
                    record
                        .value
                        .as_str()
                        .is_some_and(|data| data.contains("subtask done"))
                );
                wakes += 1;
                restarted.commit_with(
                    None,
                    &[orbist_store::Change::Delete {
                        scope: Scope::Engine,
                        key: record.key,
                    }],
                )?;
            }
        }
        assert_eq!(wakes, 1);
        assert!(
            restarted
                .assignment(&AttemptRef {
                    task_id: child.clone(),
                    attempt_id: AttemptId("1".into()),
                })
                .and_then(|a| a.execution.as_deref())
                .is_some_and(|e| e.parent_notified)
        );
    }
    Ok(())
}

#[tokio::test]
async fn result_delivered_to_parent_once_after_coordinator_restart() -> TestResult {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("orbist.redb");
    let repo_dir = dir.path().join("git-proj");

    let network = MemoryNetwork::new();
    let home_net = network.bind(identity("home"), address(1));
    let worker_net = network.bind(identity("worker-parent"), address(2));
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut coord = Coordinator::restore(
        home_net.local_identity().clone(),
        home_net.local_address(),
        Store::open(&db)?,
    )?;

    let (git_id, repo) = register_git_project(&mut coord, &repo_dir)?;
    device.accept_offer(coord.issue_offer("worker-parent", Role::Worker, LATER)?);

    let prof = vec![profile_for(git_id.0, &repo)];
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 2, 5_000, None),
        5_000,
    )
    .await?;

    let parent = submit_task(&mut coord, git_id, "req-parent", "plan")?;
    let child = submit_task(&mut coord, git_id, "req-child", "sub")?;
    assert!(desktop::fleet::delegate(&mut coord, &parent.0, &child.0, " ").is_err());
    desktop::fleet::delegate(&mut coord, &parent.0, &child.0, "Deliver requested change")?;
    desktop::queue_run(&mut coord, &child.0)?;

    let programs = Programs::none();
    let _ = desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?;
    let batch = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 2, 6_000, None),
        6_000,
    )
    .await?;
    let order = batch.order.ok_or("expected child order")?;
    assert_eq!(order.origin, parent.0);
    assert!(order.prompt.contains("Deliver requested change"));
    assert!(order.prompt.contains("do not retry or raise limits"));

    let start_event = make_event(
        &order,
        1,
        Status::Started,
        "started",
        Some(started_stamp(&repo_dir)),
        0,
    );
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 1, 6_500, Some(start_event)),
        6_500,
    )
    .await?;
    assert_eq!(count_inbox(&coord, &parent)?, 0);
    drop(coord);
    let done_event = make_event(&order, 2, Status::Completed, "subtask done", None, 150);
    let mut coord = Coordinator::restore(
        home_net.local_identity().clone(),
        home_net.local_address(),
        Store::open(&db)?,
    )?;
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof, 2, 7_000, Some(done_event)),
        7_000,
    )
    .await?;

    drop(coord);
    verify_delivered_once(&home_net, &db, dir.path(), &parent, &child)
}

#[tokio::test]
async fn retirement_preview_abort_and_emergency_revoke_via_fleet_actions() -> TestResult {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("orbist.redb");
    let network = MemoryNetwork::new();
    let home_net = network.bind(identity("home"), address(1));
    let first_net = network.bind(identity("worker-a"), address(2));
    let second_net = network.bind(identity("worker-b"), address(3));
    let key_a = first_net.local_identity().node_key.clone();
    let key_b = second_net.local_identity().node_key.clone();
    let mut dev_a = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut dev_b = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut coord = Coordinator::restore(
        home_net.local_identity().clone(),
        home_net.local_address(),
        Store::open(&db)?,
    )?;

    dev_a.accept_offer(coord.issue_offer("worker-a", Role::Worker, LATER)?);
    dev_b.accept_offer(coord.issue_offer("worker-b", Role::Worker, LATER)?);
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut dev_a,
        &first_net,
        &poll_with(vec![], 1, 5_000, None),
        5_000,
    )
    .await?;
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut dev_b,
        &second_net,
        &poll_with(vec![], 1, 5_000, None),
        5_000,
    )
    .await?;

    desktop::fleet::apply(
        &mut coord,
        &Action::PreviewRetirement {
            worker: key_a.clone(),
        },
        5_500,
    )
    .map_err(std::io::Error::other)?;
    assert_eq!(desktop::fleet::view(&coord, 5_500)?.proposals.len(), 1);

    desktop::fleet::apply(
        &mut coord,
        &Action::AbortRetirement {
            worker: key_a.clone(),
        },
        5_600,
    )
    .map_err(std::io::Error::other)?;
    assert_eq!(desktop::fleet::view(&coord, 5_600)?.proposals.len(), 0);

    desktop::fleet::apply(
        &mut coord,
        &Action::Retire {
            worker: key_a.clone(),
        },
        5_700,
    )
    .map_err(std::io::Error::other)?;
    assert!(personal_cloud::is_machine_forgotten(&coord, &key_a)?);

    desktop::fleet::apply(
        &mut coord,
        &Action::EmergencyRevoke {
            worker: key_b.clone(),
            reason: "lost device".into(),
        },
        5_800,
    )
    .map_err(std::io::Error::other)?;
    assert!(personal_cloud::emergency_revoke_receipt(&coord, &key_b)?.is_some());
    Ok(())
}

fn run_detail(coord: &Coordinator, task: &TaskId) -> Result<(RunState, String), Box<dyn Error>> {
    let run = desktop::runs(coord)?
        .into_iter()
        .find(|r| r.task == task.0)
        .ok_or("missing projected run")?;
    Ok((run.state, run.detail))
}

fn store_lease(coord: &mut Coordinator, holder: &str, epoch: u64) -> TestResult {
    orbist_engine::execution::store_lease(
        &mut desktop::Journal(coord),
        &orbist_engine::execution::Lease {
            account: "acct-1".into(),
            holder: holder.into(),
            epoch,
            bound: false,
            refreshing: false,
        },
    )?;
    Ok(())
}

#[tokio::test]
async fn child_order_inherits_narrowed_grants_and_requires_the_live_account_lease() -> TestResult {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("orbist.redb");
    let repo_dir = dir.path().join("git-proj");

    let network = MemoryNetwork::new();
    let home_net = network.bind(identity("home"), address(1));
    let worker_net = network.bind(identity("worker-lease"), address(2));
    let worker_key = worker_net.local_identity().node_key.clone();
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut coord = Coordinator::restore(
        home_net.local_identity().clone(),
        home_net.local_address(),
        Store::open(&db)?,
    )?;

    let (git_id, repo) = register_git_project(&mut coord, &repo_dir)?;
    device.accept_offer(coord.issue_offer("worker-lease", Role::Worker, LATER)?);
    let mut wide = profile_for(git_id.0, &repo);
    wide.grants = vec!["read".into(), "write".into(), "admin".into()];
    let prof = vec![wide];
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 2, 5_000, None),
        5_000,
    )
    .await?;

    let conversation = NavigationTarget::Project(git_id).conversation().0;
    work::grant(&mut coord, &conversation, "read")?;
    work::grant(&mut coord, &conversation, "write")?;
    let parent = submit_task(&mut coord, git_id, "req-parent", "plan")?;
    let child = submit_task(&mut coord, git_id, "req-child", "split")?;
    let grandchild = submit_task(&mut coord, git_id, "req-grandchild", "leaf")?;
    desktop::fleet::delegate(&mut coord, &parent.0, &child.0, "Deliver requested change")?;
    desktop::fleet::delegate(
        &mut coord,
        &child.0,
        &grandchild.0,
        "Deliver requested change",
    )?;
    work::grant(&mut coord, &conversation, "admin")?;

    store_lease(&mut coord, "node-elsewhere", 3)?;
    desktop::queue_run(&mut coord, &grandchild.0)?;
    let programs = Programs::none();
    let _ = desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?;
    assert!(coord.assignments().next().is_none());
    let (state, detail) = run_detail(&coord, &grandchild)?;
    assert_eq!(state, RunState::Waiting);
    assert!(detail.contains("No eligible worker"), "{detail}");

    desktop::fleet::set_placement(
        &mut coord,
        git_id,
        &Placement::Worker(worker_key.clone()),
        5_000,
    )?;
    let _ = desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?;
    assert!(coord.assignments().next().is_none());
    let (_, detail) = run_detail(&coord, &grandchild)?;
    assert!(detail.contains("account lease"), "{detail}");

    store_lease(&mut coord, &worker_key.0, 4)?;
    let _ = desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?;
    let batch = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof, 2, 6_000, None),
        6_000,
    )
    .await?;
    let order = batch.order.ok_or("expected grandchild order")?;
    assert_eq!(order.attempt.task_id, grandchild);
    assert_eq!(order.origin, child.0);
    assert_eq!(
        order.profile.grants,
        vec!["read".to_owned(), "write".to_owned()]
    );
    assert_eq!(order.profile.account, "acct-1");
    Ok(())
}

async fn start_delivered(
    coord: &mut Coordinator,
    nets: (&MemoryTransport, &MemoryTransport),
    device: &mut Device,
    prof: &[Profile],
    repo_dir: &Path,
    free_before_start: u32,
    at_ms: u64,
) -> Result<Order, Box<dyn Error>> {
    let (home_net, worker_net) = nets;
    let batch = poll_worker(
        coord,
        home_net,
        device,
        worker_net,
        &poll_with(prof.to_vec(), free_before_start, at_ms, None),
        at_ms,
    )
    .await?;
    let order = batch.order.ok_or("expected order")?;
    let started = make_event(
        &order,
        1,
        Status::Started,
        "working",
        Some(started_stamp(repo_dir)),
        0,
    );
    let _ = poll_worker(
        coord,
        home_net,
        device,
        worker_net,
        &poll_with(
            prof.to_vec(),
            free_before_start - 1,
            at_ms + 100,
            Some(started),
        ),
        at_ms + 100,
    )
    .await?;
    Ok(order)
}

#[tokio::test]
async fn subtree_stop_survives_offline_worker_and_restart_and_cancels_pending_descendants()
-> TestResult {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("orbist.redb");
    let repo_dir = dir.path().join("git-proj");

    let network = MemoryNetwork::new();
    let home_net = network.bind(identity("home"), address(1));
    let worker_net = network.bind(identity("worker-tree"), address(2));
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut coord = Coordinator::restore(
        home_net.local_identity().clone(),
        home_net.local_address(),
        Store::open(&db)?,
    )?;

    let (git_id, repo) = register_git_project(&mut coord, &repo_dir)?;
    device.accept_offer(coord.issue_offer("worker-tree", Role::Worker, LATER)?);
    let prof = vec![profile_for(git_id.0, &repo)];
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 2, 5_000, None),
        5_000,
    )
    .await?;

    let parent = submit_task(&mut coord, git_id, "req-root", "plan")?;
    let running = submit_task(&mut coord, git_id, "req-running", "sub one")?;
    let pending = submit_task(&mut coord, git_id, "req-pending", "sub two")?;
    let unrelated = submit_task(&mut coord, git_id, "req-other", "other")?;
    desktop::fleet::delegate(&mut coord, &parent.0, &running.0, "Verify")?;
    desktop::fleet::delegate(&mut coord, &running.0, &pending.0, "Verify")?;

    let programs = Programs::none();
    desktop::queue_run(&mut coord, &parent.0)?;
    let _ = desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?;
    let nets = (&home_net, &worker_net);
    let root = start_delivered(&mut coord, nets, &mut device, &prof, &repo_dir, 2, 6_000).await?;
    desktop::queue_run(&mut coord, &running.0)?;
    let _ = desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?;
    let child = start_delivered(&mut coord, nets, &mut device, &prof, &repo_dir, 1, 6_500).await?;
    assert_eq!(child.attempt.task_id, running);

    desktop::queue_run(&mut coord, &pending.0)?;
    desktop::queue_run(&mut coord, &unrelated.0)?;
    let _ = desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?;
    assert_eq!(run_detail(&coord, &pending)?.0, RunState::Waiting);

    desktop::fleet::apply(
        &mut coord,
        &Action::StopTree {
            attempt: root.attempt.clone(),
        },
        7_000,
    )?;
    assert!(run_detail(&coord, &parent)?.1.contains("Stop requested"));
    assert!(run_detail(&coord, &running)?.1.contains("Stop requested"));
    let (state, detail) = run_detail(&coord, &pending)?;
    assert_eq!(state, RunState::Failed);
    assert!(detail.contains("Stopped with its parent"), "{detail}");
    assert_eq!(run_detail(&coord, &unrelated)?.0, RunState::Waiting);

    drop(coord);
    let mut coord = Coordinator::restore(
        home_net.local_identity().clone(),
        home_net.local_address(),
        Store::open(&db)?,
    )?;
    let batch = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 0, 9_000, None),
        9_000,
    )
    .await?;
    let mut stops = batch.stops.clone();
    stops.sort_by(|a, b| a.task_id.0.cmp(&b.task_id.0));
    let mut expected = vec![root.attempt.clone(), child.attempt.clone()];
    expected.sort_by(|a, b| a.task_id.0.cmp(&b.task_id.0));
    assert_eq!(stops, expected);
    assert!(batch.order.is_none());

    for (at, order) in [(9_500, &root), (9_600, &child)] {
        let cancelled = make_event(order, 2, Status::Cancelled, "stopped", None, 0);
        let _ = poll_worker(
            &mut coord,
            &home_net,
            &mut device,
            &worker_net,
            &poll_with(prof.clone(), 2, at, Some(cancelled)),
            at,
        )
        .await?;
    }
    let _ = desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?;
    assert!(run_detail(&coord, &parent)?.1.contains("Stopped"));
    assert!(run_detail(&coord, &running)?.1.contains("Stopped"));
    assert!(!coord.assignments().any(|(a, _)| a.task_id == pending));
    assert_eq!(run_detail(&coord, &pending)?.0, RunState::Failed);
    Ok(())
}

fn upgrade(profile: &mut Profile, stamp: &mut Started, now: u64) {
    profile.driver = "codex".into();
    profile.account = "acct-2".into();
    profile.revision = 2;
    stamp.machine = "renamed".into();
    stamp.driver.clone_from(&profile.driver);
    stamp.version = Some("2.0.0".into());
    stamp.masked_account = "acct-***2".into();
    stamp.revision = 2;
    stamp.at_ms = now;
}

#[tokio::test]
async fn attempt_placement_and_start_stamp_survive_worker_upgrade_and_restart() -> TestResult {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("orbist.redb");
    let repo_dir = dir.path().join("git-proj");
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let worker = network.bind(identity("worker-b"), address(2));
    let target = worker.local_identity().node_key.clone();
    let restore = || Coordinator::restore(identity("home"), address(1), Store::open(&db)?);
    let mut coord = restore()?;
    let (project, repo) = register_git_project(&mut coord, &repo_dir)?;
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    device.accept_offer(coord.issue_offer("worker-b", Role::Worker, LATER)?);
    let mut profile = profile_for(project.0, &repo);
    let mut stamp = started_stamp(&repo_dir);
    stamp.options = vec!["effort=high".into()];
    let task = submit_task(&mut coord, project, "req", "build")?;
    let programs = Programs::none();
    let mut expected = Vec::new();
    for number in 1..=2 {
        let now = number * 6_000;
        if number == 2 {
            upgrade(&mut profile, &mut stamp, now);
        }
        let request = |at, event| poll_with(vec![profile.clone()], 2, at, event);
        poll_worker(
            &mut coord,
            &home,
            &mut device,
            &worker,
            &request(now, None),
            now,
        )
        .await?;
        let id = AttemptRef {
            task_id: task.clone(),
            attempt_id: AttemptId(number.to_string()),
        };
        desktop::fleet::set_placement(
            &mut coord,
            project,
            &Placement::Worker(target.clone()),
            now,
        )?;
        desktop::queue_run(&mut coord, &task.0)?;
        assert!(desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?.is_empty());
        let order = poll_worker(
            &mut coord,
            &home,
            &mut device,
            &worker,
            &request(now + 1, None),
            now + 1,
        )
        .await?
        .order
        .ok_or("missing order")?;
        assert_eq!(order.attempt, id);
        assert_eq!(order.worker, target);
        let start = make_event(
            &order,
            1,
            Status::Started,
            "started",
            Some(stamp.clone()),
            0,
        );
        let done = make_event(&order, 2, Status::Completed, "done", None, 10);
        for event in [start, done] {
            let at = now + 1 + event.report.sequence;
            poll_worker(
                &mut coord,
                &home,
                &mut device,
                &worker,
                &request(at, Some(event)),
                at,
            )
            .await?;
        }
        assert!(desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?.is_empty());
        expected.push((id, stamp.clone()));
    }
    desktop::fleet::set_placement(&mut coord, project, &Placement::Here, 13_000)?;
    drop(coord);
    let coord = restore()?;
    let view = desktop::fleet::view(&coord, 13_000)?;
    assert_eq!(view.attempts.len(), 2);
    for (id, original) in expected {
        let row = view
            .attempts
            .iter()
            .find(|a| a.id == id)
            .ok_or("missing history")?;
        assert_eq!(row.worker, target);
        assert_eq!(row.project, project.0);
        assert_eq!(row.started.as_ref(), Some(&original));
    }
    Ok(())
}

#[tokio::test]
async fn lost_refusal_blocks_reassignment_until_replay_and_fences_the_delayed_order() -> TestResult
{
    let dir = tempfile::tempdir()?;
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let first = network.bind(identity("worker-b"), address(2));
    let second = network.bind(identity("worker-c"), address(3));
    let mut coord = Coordinator::restore(
        identity("home"),
        address(1),
        Store::open(&dir.path().join("home"))?,
    )?;
    let (project, repo) = register_git_project(&mut coord, &dir.path().join("git-proj"))?;
    let profile = profile_for(project.0, &repo);
    let offer = coord.issue_offer("worker-b", Role::Worker, LATER)?;
    let reopen = || -> Result<Device, Box<dyn Error>> {
        let mut device = Device::persistent(
            DeviceKey::from_secret(&[7; 32]),
            Role::Worker,
            Store::open(&dir.path().join("worker"))?,
        )?;
        device.accept_offer(offer.clone());
        Ok(device)
    };
    let mut b = reopen()?;
    let mut c = Device::new(DeviceKey::generate()?, Role::Worker);
    c.accept_offer(coord.issue_offer("worker-c", Role::Worker, LATER)?);
    let poll = async |coord: &mut Coordinator,
                      device: &mut Device,
                      worker: &MemoryTransport,
                      now,
                      event| {
        let request = poll_with(vec![profile.clone()], 1, now, event);
        poll_worker(coord, &home, device, worker, &request, now).await
    };
    poll(&mut coord, &mut b, &first, 1000, None).await?;
    poll(&mut coord, &mut c, &second, 1100, None).await?;
    let task = submit_task(&mut coord, project, "req", "build")?;
    let programs = Programs::none();
    let prepare =
        |coord: &mut Coordinator| desktop::prepare_runs(coord, setup_empty(dir.path(), &programs));
    let queue = |coord: &mut Coordinator, worker: &MemoryTransport| -> TestResult {
        let pin = Placement::Worker(worker.local_identity().node_key.clone());
        let now = coord.now().0;
        desktop::fleet::set_placement(coord, project, &pin, now)?;
        desktop::queue_run(coord, &task.0)?;
        assert!(prepare(coord)?.is_empty());
        Ok(())
    };
    queue(&mut coord, &first)?;
    let order = poll(&mut coord, &mut b, &first, 1200, None)
        .await?
        .order
        .ok_or("missing first order")?;
    b.set_draining(true)?;
    let admit = |b: &mut Device| b.admit_order(&order.attempt, &order.worker, [1; 32]);
    let refusal = admit(&mut b)?;
    drop(b);
    queue(&mut coord, &second)?;
    let early = poll(&mut coord, &mut c, &second, 1300, None).await?;
    assert!(early.order.is_none());
    let mut b = reopen()?;
    b.set_draining(false)?;
    let retry = poll(&mut coord, &mut b, &first, 1400, None).await?;
    assert_eq!(retry.order.as_ref(), Some(&order));
    assert_eq!(admit(&mut b)?, refusal);
    let Answer(Settled(Outcome::NotStarted {
        ref reason,
        refused: Some(FencedRefusal::Cordoned),
    })) = refusal
    else {
        return Err("expected durable drain refusal".into());
    };
    let status = Status::PreparationFailed { can_retry: true };
    let event = make_event(&order, 1, status, reason, None, 0);
    poll(&mut coord, &mut b, &first, 1500, Some(event)).await?;
    assert!(prepare(&mut coord)?.is_empty());
    queue(&mut coord, &second)?;
    let next = poll(&mut coord, &mut c, &second, 1600, None)
        .await?
        .order
        .ok_or("missing reassignment")?;
    assert_eq!(next.attempt.task_id, task);
    assert_ne!(next.attempt, order.attempt);
    assert_eq!(
        c.admit_order(&next.attempt, &next.worker, [2; 32])?,
        Admitted
    );
    assert!(c.mark_started(&next.attempt, [2; 32], "thread".into(), "run".into())?);
    assert_eq!(admit(&mut b)?, refusal);
    assert_eq!(b.executions(), 0);
    assert_eq!(c.executions(), 1);
    Ok(())
}

#[test]
fn constraint_maps_live_wait_reasons() {
    assert_eq!(
        desktop::fleet::constraint("Offline. Reconnect the worker."),
        Some("Availability")
    );
    assert_eq!(
        desktop::fleet::constraint("No eligible worker. Stale readings. Refresh the worker."),
        Some("Availability")
    );
    assert_eq!(
        desktop::fleet::constraint("The project folder is unavailable."),
        Some("Locality")
    );
    assert_eq!(
        desktop::fleet::constraint(
            "No eligible worker. The project repository is not approved on the worker."
        ),
        Some("Locality")
    );
    assert_eq!(
        desktop::fleet::constraint("local sign in missing"),
        Some("Capability")
    );
    assert_eq!(
        desktop::fleet::constraint("no sign-in for this account"),
        Some("Capability")
    );
    assert_eq!(
        desktop::fleet::constraint("Account exhausted. No eligible sibling."),
        Some("Quota")
    );
    assert_eq!(desktop::fleet::constraint("over budget"), Some("Policy"));
    assert_eq!(
        desktop::fleet::constraint(
            "No eligible worker. The account lease is held by another computer. Move the account to this computer in Devices or choose its holder."
        ),
        Some("Policy")
    );
    assert_eq!(desktop::fleet::constraint("busy"), Some("Capacity"));
    assert_eq!(
        desktop::fleet::constraint("No eligible worker. All worker slots are reserved."),
        Some("Capacity")
    );
    assert_eq!(
        desktop::fleet::constraint(
            "No eligible worker. Check connectivity, project access, provider and capacity in Devices."
        ),
        None
    );
    assert_eq!(desktop::fleet::constraint(""), None);
    assert_eq!(
        desktop::fleet::constraint("Assigned. Waiting for the provider to start."),
        None
    );
}

#[tokio::test]
async fn place_attributes_specific_worker_constraint_instead_of_vague_message() -> TestResult {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("orbist.redb");
    let repo_dir = dir.path().join("git-proj");

    let network = MemoryNetwork::new();
    let home_net = network.bind(identity("home"), address(1));
    let worker_net = network.bind(identity("worker-attr"), address(2));
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut coord = Coordinator::restore(
        home_net.local_identity().clone(),
        home_net.local_address(),
        Store::open(&db)?,
    )?;

    let (git_id, repo) = register_git_project(&mut coord, &repo_dir)?;
    device.accept_offer(coord.issue_offer("worker-attr", Role::Worker, LATER)?);
    let worker_key = worker_net.local_identity().node_key.clone();
    let prof = vec![profile_for(git_id.0, &repo)];

    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof.clone(), 0, 5_000, None),
        5_000,
    )
    .await?;
    let task = submit_task(&mut coord, git_id, "req-attr", "check")?;
    desktop::queue_run(&mut coord, &task.0)?;
    let programs = Programs::none();
    assert!(desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?.is_empty());
    let (state, detail) = run_detail(&coord, &task)?;
    assert_eq!(state, RunState::Waiting);
    assert!(detail.contains("No eligible worker"), "{detail}");
    assert_eq!(desktop::fleet::constraint(&detail), Some("Capacity"));

    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(prof, 2, 6_000, None),
        6_000,
    )
    .await?;
    desktop::fleet::set_participation(&mut coord, &worker_key, Participation::ExplicitOnly)?;
    assert!(desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?.is_empty());
    let (_, detail) = run_detail(&coord, &task)?;
    assert!(detail.contains("No eligible worker"), "{detail}");
    assert_eq!(desktop::fleet::constraint(&detail), Some("Policy"));

    desktop::fleet::set_participation(&mut coord, &worker_key, Participation::Automatic)?;
    let other_prof = vec![profile_for(git_id.0 + 1, "other-repo")];
    let _ = poll_worker(
        &mut coord,
        &home_net,
        &mut device,
        &worker_net,
        &poll_with(other_prof, 2, 7_000, None),
        7_000,
    )
    .await?;
    assert!(desktop::prepare_runs(&mut coord, setup_empty(dir.path(), &programs))?.is_empty());
    let (_, detail) = run_detail(&coord, &task)?;
    assert!(detail.contains("No eligible worker"), "{detail}");
    assert_eq!(desktop::fleet::constraint(&detail), Some("Locality"));
    Ok(())
}

#[test]
fn a_home_move_ships_projects_from_every_workspace() -> TestResult {
    let folder = tempfile::tempdir()?;
    let store = Store::open(&folder.path().join("home.redb"))?;
    let mut home = Coordinator::restore(identity("home"), address(1), store)?;
    let first = folder.path().join("first/app");
    let second = folder.path().join("second/app");
    fs::create_dir_all(&first)?;
    fs::create_dir_all(&second)?;
    work::register(&mut home, &first, &[])?;
    let other = work::create_workspace(&mut home, "Other")?;
    work::switch_workspace(&mut home, &other.id)?;
    work::register(&mut home, &second, &[])?;
    let mut shipped: Vec<_> = desktop::fleet::home_move_projects(&home)?
        .into_iter()
        .map(|project| (project.root, project.name))
        .collect();
    shipped.sort();
    assert_eq!(
        shipped,
        [
            (first, "project-1".to_owned()),
            (second, "project-2".to_owned())
        ]
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn this_process_is_identified_and_a_missing_process_is_not() {
    use orbist_engine::desktop::HostProcesses;
    use orbist_fleet::Processes;
    let found = HostProcesses.identity(std::process::id());
    assert!(found.is_some_and(|found| found.command.contains("desktop_fleet")));
    assert_eq!(HostProcesses.identity(u32::MAX), None);
}

#[cfg(target_os = "linux")]
#[test]
fn a_new_process_is_identified_by_its_full_command_line() {
    use orbist_engine::desktop::HostProcesses;
    use orbist_fleet::Processes;
    let wrong = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..16)
            .map(|_| {
                scope.spawn(|| {
                    (0..200)
                        .filter_map(|_| {
                            let mut child = Command::new("sleep").arg("60").spawn().expect("spawn");
                            let found = HostProcesses.identity(child.id());
                            child.kill().expect("kill");
                            child.wait().expect("wait");
                            let command = found.map(|found| found.command);
                            (command.as_deref() != Some("sleep 60")).then_some(command)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("worker"))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        wrong,
        [],
        "{} of 3200 were wrong: {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(6)]
    );
}
