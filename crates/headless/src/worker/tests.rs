use std::{
    error::Error,
    fs, io,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_engine::{
    execution::{self, Cause, CutOff, DriveError, Programs},
    work::repository_identity,
};
use orbist_fleet::checkpoint::{CheckpointError, checkout::Reservation};
use orbist_fleet::{Coordinator, Device, exchange};
use orbist_net::{MemoryNetwork, MemoryTransport};
use orbist_protocol::{
    AttemptState, DeviceKey, NodeKey, PeerIdentity, Role, TailnetId, Timestamp,
    workload::{Batch, Order, Profile, Receipt},
};
use orbist_remote::control::Status;
use orbist_store::Store;

use super::{Worker, configure};

type TestResult = Result<(), Box<dyn Error>>;

static HANDOFF_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

fn identity(name: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId("acme".to_owned()),
        device_name: name.to_owned(),
    }
}

fn address(last: u8) -> SocketAddr {
    SocketAddr::from(([100, 64, 0, last], 4100))
}

fn attempt(task: &str, run: &str) -> AttemptRef {
    AttemptRef {
        task_id: TaskId(task.to_owned()),
        attempt_id: AttemptId(run.to_owned()),
    }
}

fn init_git_repo(directory: &Path) -> Result<String, Box<dyn Error>> {
    fs::create_dir_all(directory)?;
    let run = |args: &[&str]| -> Result<(), Box<dyn Error>> {
        let output = Command::new("git")
            .current_dir(directory)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args)
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(String::from_utf8_lossy(&output.stderr)).into());
        }
        Ok(())
    };
    run(&["init"])?;
    run(&["config", "user.email", "worker@orbist.test"])?;
    run(&["config", "user.name", "Worker Test"])?;
    fs::write(directory.join("README.md"), "initial\n")?;
    run(&["add", "README.md"])?;
    run(&["commit", "-m", "init"])?;
    Ok(repository_identity(directory)?)
}

#[cfg(unix)]
fn write_executable(directory: &Path, name: &str, body: &str) -> Result<PathBuf, Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(directory)?;
    let path = directory.join(name);
    fs::write(&path, body)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
    Ok(path)
}

#[cfg(unix)]
fn fake_codex_script() -> &'static str {
    "#!/bin/sh\n\
if [ \"$1\" = \"--version\" ]; then\n\
  echo \"codex 0.142.0\"\n\
  exit 0\n\
fi\n\
read -r _line1\n\
echo '{\"id\":1,\"result\":{}}'\n\
read -r _line2\n\
read -r _line3\n\
echo '{\"id\":2,\"result\":{\"thread\":{\"id\":\"thread-1\"}}}'\n\
read -r _line4\n\
echo '{\"id\":3,\"result\":{}}'\n\
printf '%s\\n' \"$$\" > worker-proof.txt\n\
if [ -f handoff-edit.txt ]; then\n\
  echo \"continued\" > successor-edit.txt\n\
fi\n\
echo '{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"tokenUsage\":{\"last\":{\"totalTokens\":42}}}}'\n\
echo '{\"method\":\"item/agentMessage/delta\",\"params\":{\"delta\":\"done from worker\"}}'\n\
echo '{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"status\":\"completed\"}}}'\n"
}

#[cfg(unix)]
fn fake_blocking_claude_script() -> &'static str {
    "#!/bin/sh\n\
if [ \"$1\" = \"--version\" ]; then\n\
  echo \"claude 1.2.3\"\n\
  exit 0\n\
fi\n\
read -r _line1\n\
echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"sess-block\"}'\n\
while read -r _block; do :; done\n"
}

struct TestFleet {
    coordinator: Coordinator,
    home: MemoryTransport,
    transport: MemoryTransport,
    offer: orbist_protocol::PairingOffer,
    ledger: PathBuf,
}

impl TestFleet {
    fn new(root: &Path) -> Result<Self, Box<dyn Error>> {
        orbist_fleet::checkpoint::checkout::configure(
            std::env::temp_dir().join(format!("orbist-worker-leases-{}", std::process::id())),
        );
        let network = MemoryNetwork::new();
        let home = network.bind(identity("home"), address(1));
        let transport = network.bind(identity("box"), address(2));
        let mut coordinator = Coordinator::new(identity("home"), address(1));
        let offer = coordinator.issue_offer("box", Role::Worker, Timestamp(1000))?;
        Ok(Self {
            coordinator,
            home,
            transport,
            offer,
            ledger: root.join("ledger.redb"),
        })
    }

    async fn open_device(&mut self) -> Result<Device, Box<dyn Error>> {
        let mut device = Device::persistent(
            DeviceKey::from_secret(&[7; 32]),
            Role::Worker,
            Store::open(&self.ledger)?,
        )?;
        device.accept_offer(self.offer.clone());
        exchange(
            &mut self.coordinator,
            &self.home,
            &mut device,
            &self.transport,
            Timestamp(1),
        )
        .await?;
        Ok(device)
    }

    fn worker_node() -> NodeKey {
        identity("box").node_key
    }
}

fn wait_for_event(
    worker: &mut Worker,
    device: &mut Device,
    mut now_ms: u64,
) -> Result<orbist_protocol::workload::Event, Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let poll = worker.poll(device, now_ms)?;
        if let Some(event) = poll.event {
            return Ok(event);
        }
        now_ms += 50;
        thread::sleep(Duration::from_millis(25));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "timed out waiting for worker event",
    )
    .into())
}

fn receive_batch(
    worker: &mut Worker,
    device: &mut Device,
    order: Option<Order>,
    stops: Vec<AttemptRef>,
) -> io::Result<()> {
    let generation = device.authenticated_generation().unwrap_or(0);
    worker.receive(
        device,
        Batch {
            generation,
            receipt: None,
            order,
            stops,
            transfer: None,
        },
    )
}

fn ack(
    worker: &mut Worker,
    device: &mut Device,
    attempt: &AttemptRef,
    sequence: u64,
) -> Result<(), Box<dyn Error>> {
    let generation = device.authenticated_generation().unwrap_or(0);
    worker.receive(
        device,
        Batch {
            generation,
            receipt: Some(Receipt {
                attempt: attempt.clone(),
                sequence,
            }),
            order: None,
            stops: Vec::new(),
            transfer: None,
        },
    )?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn successful_native_codex_run_edits_worktree_and_persists_across_restart() -> TestResult {
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("repo");
    let repo_id = init_git_repo(&repo)?;
    let bin = temp.path().join("bin");
    write_executable(&bin, "codex", fake_codex_script())?;
    let programs = Programs::confined(bin.as_os_str(), temp.path());
    let state = temp.path().join("worker");

    let local_profile = Profile {
        project: 7,
        repository: repo_id.clone(),
        revision: 3,
        driver: "codex".to_owned(),
        account: "system-codex".to_owned(),
        grants: vec!["read".to_owned(), "write".to_owned()],
    };
    configure(&state, &repo, &local_profile)?;

    let mut fleet = TestFleet::new(temp.path())?;
    let mut device = fleet.open_device().await?;
    let node = TestFleet::worker_node();
    let mut worker = Worker::open(&state, &programs, &node)?;

    let initial = worker.poll(&mut device, 1000)?;
    assert_eq!(initial.observed_ms, 1000);
    assert_eq!(initial.capacity, 1);
    assert_eq!(initial.profiles, vec![local_profile.clone()]);
    assert!(initial.transfer.is_none());
    assert!(initial.event.is_none());

    let run_ref = attempt("ORB-52", "1");
    let order = Order {
        attempt: run_ref.clone(),
        origin: "first-mate".to_owned(),
        worker: node.clone(),
        profile: Profile {
            grants: vec!["read".to_owned()],
            ..local_profile.clone()
        },
        prompt: "prove execution".to_owned(),
        instructions: vec!["be concise".to_owned()],
        handoff: None,
    };
    receive_batch(&mut worker, &mut device, Some(order.clone()), Vec::new())?;
    assert_eq!(device.executions(), 1);

    let started = wait_for_event(&mut worker, &mut device, 1100)?;
    assert_eq!(started.report.sequence, 1);
    assert_eq!(started.report.status, Status::Started);
    assert_eq!(started.report.scope.origin, "first-mate");
    assert_eq!(started.report.scope.task, "ORB-52");
    assert_eq!(started.report.scope.run, "1");
    assert_eq!(started.report.scope.worker, node.0);
    let stamp = started
        .started
        .ok_or_else(|| io::Error::other("missing started stamp"))?;
    assert_eq!(stamp.machine, node.0);
    assert_eq!(stamp.driver, "codex");
    assert_eq!(stamp.version.as_deref(), Some("codex 0.142.0"));
    assert_eq!(stamp.masked_account, "system-codex");
    assert_eq!(stamp.permission, "read");
    assert_eq!(stamp.revision, 3);
    assert!(stamp.pid > 0);
    ack(&mut worker, &mut device, &run_ref, 1)?;

    let completed = wait_for_event(&mut worker, &mut device, 1200)?;
    assert_eq!(completed.report.sequence, 2);
    assert_eq!(completed.report.status, Status::Completed);
    assert_eq!(completed.report.summary, "done from worker");
    assert_eq!(completed.tokens, 42);
    assert!(completed.started.is_none());
    ack(&mut worker, &mut device, &run_ref, 2)?;

    let worktree = worker.workspace(&run_ref)?;
    assert!(worktree.join("worker-proof.txt").is_file());
    assert!(!repo.join("worker-proof.txt").exists());
    assert_eq!(worker.repository(&local_profile)?, fs::canonicalize(&repo)?);

    drop(worker);
    drop(device);

    let mut restarted_device = fleet.open_device().await?;
    let mut restarted_worker = Worker::open(&state, &programs, &node)?;
    assert_eq!(restarted_worker.workspace(&run_ref)?, worktree);
    receive_batch(
        &mut restarted_worker,
        &mut restarted_device,
        Some(order),
        Vec::new(),
    )?;
    assert_eq!(restarted_device.executions(), 0);
    let after_retry = restarted_worker.poll(&mut restarted_device, 2000)?;
    assert!(after_retry.event.is_none());
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn refuses_unauthorized_profiles_wider_grants_and_conflicting_digests() -> TestResult {
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("repo");
    let repo_id = init_git_repo(&repo)?;
    let bin = temp.path().join("bin");
    write_executable(&bin, "codex", fake_codex_script())?;
    let programs = Programs::confined(bin.as_os_str(), temp.path()).recording();
    let state = temp.path().join("worker");

    let bad_account = Profile {
        project: 1,
        repository: repo_id.clone(),
        revision: 1,
        driver: "codex".to_owned(),
        account: "sk-secret-token".to_owned(),
        grants: vec!["read".to_owned()],
    };
    assert!(configure(&state, &repo, &bad_account).is_err());

    let bad_driver = Profile {
        driver: "cursor".to_owned(),
        account: "system-cursor".to_owned(),
        ..bad_account.clone()
    };
    assert!(configure(&state, &repo, &bad_driver).is_err());

    let local_profile = Profile {
        project: 1,
        repository: repo_id,
        revision: 2,
        driver: "codex".to_owned(),
        account: "system-codex".to_owned(),
        grants: vec!["read".to_owned()],
    };
    configure(&state, &repo, &local_profile)?;

    let mut fleet = TestFleet::new(temp.path())?;
    let mut device = fleet.open_device().await?;
    let node = TestFleet::worker_node();
    let mut worker = Worker::open(&state, &programs, &node)?;

    let wider = Profile {
        grants: vec!["read".to_owned(), "admin".to_owned()],
        ..local_profile.clone()
    };
    assert!(worker.repository(&wider).is_err());

    let outdated = Profile {
        revision: 1,
        ..local_profile.clone()
    };
    assert!(worker.repository(&outdated).is_err());

    let refused_ref = attempt("ORB-52", "wide");
    let wider_order = Order {
        attempt: refused_ref.clone(),
        origin: "first-mate".to_owned(),
        worker: node.clone(),
        profile: wider,
        prompt: "should fail".to_owned(),
        instructions: Vec::new(),
        handoff: None,
    };
    receive_batch(
        &mut worker,
        &mut device,
        Some(wider_order.clone()),
        Vec::new(),
    )?;
    assert_eq!(device.executions(), 0);
    let event = wait_for_event(&mut worker, &mut device, 1000)?;
    assert_eq!(
        event.report.status,
        Status::PreparationFailed { can_retry: false }
    );
    ack(&mut worker, &mut device, &refused_ref, 1)?;

    let conflicting = Order {
        prompt: "mutated payload".to_owned(),
        ..wider_order
    };
    receive_batch(&mut worker, &mut device, Some(conflicting), Vec::new())?;
    assert_eq!(device.executions(), 0);

    device.set_draining(true)?;
    let drained_ref = attempt("ORB-52", "drained");
    let drained_order = Order {
        attempt: drained_ref.clone(),
        origin: "first-mate".to_owned(),
        worker: node,
        profile: local_profile,
        prompt: "while draining".to_owned(),
        instructions: Vec::new(),
        handoff: None,
    };
    receive_batch(&mut worker, &mut device, Some(drained_order), Vec::new())?;
    let drained_event = wait_for_event(&mut worker, &mut device, 1100)?;
    assert_eq!(
        drained_event.report.status,
        Status::PreparationFailed { can_retry: true }
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_stops_running_attempt_without_affecting_newer_attempt() -> TestResult {
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("repo");
    let repo_id = init_git_repo(&repo)?;
    let bin = temp.path().join("bin");
    write_executable(&bin, "claude", fake_blocking_claude_script())?;
    write_executable(&bin, "codex", fake_codex_script())?;
    let programs = Programs::confined(bin.as_os_str(), temp.path());
    let state = temp.path().join("worker");

    let claude_profile = Profile {
        project: 2,
        repository: repo_id.clone(),
        revision: 1,
        driver: "claude".to_owned(),
        account: "system-claude".to_owned(),
        grants: Vec::new(),
    };
    let codex_profile = Profile {
        project: 2,
        repository: repo_id,
        revision: 1,
        driver: "codex".to_owned(),
        account: "system-codex".to_owned(),
        grants: Vec::new(),
    };
    configure(&state, &repo, &claude_profile)?;
    configure(&state, &repo, &codex_profile)?;

    let mut fleet = TestFleet::new(temp.path())?;
    let mut device = fleet.open_device().await?;
    let node = TestFleet::worker_node();
    let mut worker = Worker::open(&state, &programs, &node)?;

    let first = attempt("ORB-52", "1");
    receive_batch(
        &mut worker,
        &mut device,
        Some(Order {
            attempt: first.clone(),
            origin: "first-mate".to_owned(),
            worker: node.clone(),
            profile: claude_profile,
            prompt: "long turn".to_owned(),
            instructions: Vec::new(),
            handoff: None,
        }),
        Vec::new(),
    )?;

    let started = wait_for_event(&mut worker, &mut device, 1000)?;
    assert_eq!(started.report.status, Status::Started);
    ack(&mut worker, &mut device, &first, 1)?;

    let workspace = worker.runs[&first]
        .workspace
        .clone()
        .ok_or("missing workspace")?;
    assert!(matches!(
        Reservation::restore(&workspace, None),
        Err(CheckpointError::Busy(busy)) if busy.runs == ["ORB-52/1"]
    ));
    receive_batch(&mut worker, &mut device, None, vec![first.clone()])?;
    let cancelled = wait_for_event(&mut worker, &mut device, 1100)?;
    assert_eq!(cancelled.report.status, Status::Cancelled);
    drop(Reservation::restore(&workspace, None)?);
    assert!(matches!(
        device.attempt(&first),
        Some(AttemptState::Failed { .. })
    ));
    ack(&mut worker, &mut device, &first, 2)?;

    let second = attempt("ORB-52", "2");
    receive_batch(
        &mut worker,
        &mut device,
        Some(Order {
            attempt: second.clone(),
            origin: "first-mate".to_owned(),
            worker: node,
            profile: codex_profile,
            prompt: "second turn".to_owned(),
            instructions: Vec::new(),
            handoff: None,
        }),
        vec![first.clone()],
    )?;
    let stale = DriveError::CutOff(CutOff {
        cause: Cause::Auth,
        pool: "claude".into(),
        resets_at: None,
    });
    worker.settle_finished(&mut device, &first, false, Err(stale))?;
    assert_eq!(worker.runs[&second].lifecycle, super::Lifecycle::Running);
    assert!(execution::available(
        &worker.pools,
        "system-claude",
        "claude",
        1
    )?);
    assert!(execution::held_assignments(&worker.pools)?.is_empty());
    let second_started = wait_for_event(&mut worker, &mut device, 1200)?;
    assert_eq!(second_started.report.status, Status::Started);
    ack(&mut worker, &mut device, &second, 1)?;
    let second_done = wait_for_event(&mut worker, &mut device, 1300)?;
    assert_eq!(second_done.report.status, Status::Completed);
    Ok(())
}

#[tokio::test]
async fn worker_profile_uses_poll_time_across_skew_and_restart() -> TestResult {
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("repo");
    let profile = Profile {
        project: 3,
        repository: init_git_repo(&repo)?,
        revision: 1,
        driver: "claude".into(),
        account: "system-claude".into(),
        grants: Vec::new(),
    };
    let bin = temp.path().join("bin");
    write_executable(&bin, "claude", fake_blocking_claude_script())?;
    let programs = Programs::confined(bin.as_os_str(), temp.path());
    let state = temp.path().join("worker");
    configure(&state, &repo, &profile)?;
    let mut fleet = TestFleet::new(temp.path())?;
    let mut device = fleet.open_device().await?;
    let node = TestFleet::worker_node();
    let mut worker = Worker::open(&state, &programs, &node)?;
    execution::bind_pool(
        &mut worker.pools,
        "run",
        &profile.account,
        "claude",
        "Pinned:system-claude",
    )?;
    let signal = CutOff {
        cause: Cause::RateLimit,
        pool: "claude".into(),
        resets_at: Some(60),
    };
    execution::record_cut_off(&mut worker.pools, "run", 50, Some(&signal), |_| Ok(None))?;
    assert!(worker.poll(&mut device, 59_999)?.profiles.is_empty());
    drop(worker);
    let mut worker = Worker::open(&state, &programs, &node)?;
    for at in [40_000, 50_000, 59_999] {
        assert!(worker.poll(&mut device, at)?.profiles.is_empty());
    }
    assert_eq!(worker.poll(&mut device, 60_000)?.profiles, [profile]);
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn auth_cutoff_blocks_profile_across_worker_restart() -> TestResult {
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("repo");
    let repo_id = init_git_repo(&repo)?;
    let bin = temp.path().join("bin");
    write_executable(
        &bin,
        "claude",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 2.1.121; exit; fi\nread -r line\nprintf '%s' '{}'\n",
            include_str!("../../../engine/tests/fixtures/native/claude_signed_out.jsonl")
        ),
    )?;
    let programs = Programs::confined(bin.as_os_str(), temp.path());
    let state = temp.path().join("worker");

    let profile = Profile {
        project: 3,
        repository: repo_id,
        revision: 1,
        driver: "claude".to_owned(),
        account: "system-claude".to_owned(),
        grants: Vec::new(),
    };
    configure(&state, &repo, &profile)?;

    let mut fleet = TestFleet::new(temp.path())?;
    let mut device = fleet.open_device().await?;
    let node = TestFleet::worker_node();
    let mut worker = Worker::open(&state, &programs, &node)?;

    let run_ref = attempt("ORB-52", "crash-1");
    let order = Order {
        attempt: run_ref.clone(),
        origin: "first-mate".to_owned(),
        worker: node.clone(),
        profile,
        prompt: "interrupted".to_owned(),
        instructions: Vec::new(),
        handoff: None,
    };
    receive_batch(&mut worker, &mut device, Some(order.clone()), Vec::new())?;
    let unacked_start = wait_for_event(&mut worker, &mut device, 1000)?;
    assert_eq!(unacked_start.report.status, Status::Started);
    ack(&mut worker, &mut device, &run_ref, 1)?;
    let blocked = wait_for_event(&mut worker, &mut device, 1100)?;
    assert_eq!(blocked.report.status, Status::Blocked);
    drop(worker);
    let mut worker = Worker::open(&state, &programs, &node)?;
    assert!(worker.poll(&mut device, 1200)?.profiles.is_empty());
    let held =
        orbist_engine::execution::assignment(&worker.pools, &serde_json::to_string(&run_ref)?)?
            .ok_or("missing hold")?;
    assert!(held.held);
    assert_eq!(
        held.failure.ok_or("missing cause")?.cause,
        orbist_engine::execution::Cause::Auth
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn crash_recovery_reconciles_running_attempt_without_duplicate_or_guessed_result()
-> TestResult {
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("repo");
    let repo_id = init_git_repo(&repo)?;
    let bin = temp.path().join("bin");
    write_executable(&bin, "claude", fake_blocking_claude_script())?;
    let programs = Programs::confined(bin.as_os_str(), temp.path());
    let state = temp.path().join("worker");

    let profile = Profile {
        project: 3,
        repository: repo_id,
        revision: 1,
        driver: "claude".to_owned(),
        account: "system-claude".to_owned(),
        grants: Vec::new(),
    };
    configure(&state, &repo, &profile)?;

    let mut fleet = TestFleet::new(temp.path())?;
    let mut device = fleet.open_device().await?;
    let node = TestFleet::worker_node();
    let mut worker = Worker::open(&state, &programs, &node)?;

    let run_ref = attempt("ORB-52", "crash-1");
    let order = Order {
        attempt: run_ref.clone(),
        origin: "first-mate".to_owned(),
        worker: node.clone(),
        profile,
        prompt: "interrupted".to_owned(),
        instructions: Vec::new(),
        handoff: None,
    };
    receive_batch(&mut worker, &mut device, Some(order.clone()), Vec::new())?;
    let unacked_start = wait_for_event(&mut worker, &mut device, 1000)?;
    assert_eq!(unacked_start.report.status, Status::Started);
    drop(worker);
    drop(device);

    let mut recovered_device = fleet.open_device().await?;
    let mut recovered_worker = Worker::open(&state, &programs, &node)?;
    let replayed_start = wait_for_event(&mut recovered_worker, &mut recovered_device, 2000)?;
    assert_eq!(replayed_start.report.sequence, 1);
    assert_eq!(replayed_start.report.status, Status::Started);
    ack(&mut recovered_worker, &mut recovered_device, &run_ref, 1)?;

    let reconciled = wait_for_event(&mut recovered_worker, &mut recovered_device, 2100)?;
    assert_eq!(reconciled.report.sequence, 2);
    assert_eq!(reconciled.report.status, Status::Failed);
    ack(&mut recovered_worker, &mut recovered_device, &run_ref, 2)?;
    drop(recovered_worker);
    drop(recovered_device);

    for _ in 0..4 {
        let mut device = fleet.open_device().await?;
        let mut worker = Worker::open(&state, &programs, &node)?;
        receive_batch(&mut worker, &mut device, Some(order.clone()), Vec::new())?;
        assert_eq!(device.executions(), 0);
        assert!(matches!(
            device.attempt(&run_ref),
            Some(AttemptState::Failed { .. })
        ));
    }
    Ok(())
}

fn test_handoff_resolver(
    _directory: &Path,
    id: &str,
    _profile: &Profile,
    _attempt: &AttemptRef,
) -> io::Result<PathBuf> {
    if id != "handoff-1" {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "unknown handoff identifier",
        ));
    }
    HANDOFF_PATH
        .lock()
        .map_err(|_| io::Error::other("lock poisoned"))?
        .clone()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "handoff path not set"))
}

#[cfg(unix)]
#[tokio::test]
async fn handoff_order_runs_directly_in_verified_imported_workspace() -> TestResult {
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("repo");
    let repo_id = init_git_repo(&repo)?;
    let imported = temp.path().join("imported-handoff");
    init_git_repo(&imported)?;
    fs::write(imported.join("handoff-edit.txt"), "from source\n")?;
    let canonical_imported = fs::canonicalize(&imported)?;
    if let Ok(mut slot) = HANDOFF_PATH.lock() {
        *slot = Some(canonical_imported.clone());
    }

    let bin = temp.path().join("bin");
    write_executable(&bin, "codex", fake_codex_script())?;
    let programs = Programs::confined(bin.as_os_str(), temp.path());
    let state = temp.path().join("worker");

    let profile = Profile {
        project: 9,
        repository: repo_id,
        revision: 4,
        driver: "codex".to_owned(),
        account: "system-codex".to_owned(),
        grants: vec!["read".to_owned()],
    };
    configure(&state, &repo, &profile)?;

    let mut fleet = TestFleet::new(temp.path())?;
    let mut device = fleet.open_device().await?;
    let node = TestFleet::worker_node();
    let mut worker = Worker::open(&state, &programs, &node)?.with_handoff(test_handoff_resolver);

    let run_ref = attempt("ORB-52", "handoff-run");
    receive_batch(
        &mut worker,
        &mut device,
        Some(Order {
            attempt: run_ref.clone(),
            origin: "first-mate".to_owned(),
            worker: node.clone(),
            profile: profile.clone(),
            prompt: "continue move".to_owned(),
            instructions: Vec::new(),
            handoff: Some("handoff-1".to_owned()),
        }),
        Vec::new(),
    )?;

    let started = wait_for_event(&mut worker, &mut device, 1000)?;
    assert_eq!(started.report.status, Status::Started);
    ack(&mut worker, &mut device, &run_ref, 1)?;
    let completed = wait_for_event(&mut worker, &mut device, 1100)?;
    assert_eq!(completed.report.status, Status::Completed);
    ack(&mut worker, &mut device, &run_ref, 2)?;

    assert_eq!(worker.workspace(&run_ref)?, canonical_imported);
    assert!(canonical_imported.join("successor-edit.txt").is_file());

    let bad_ref = attempt("ORB-52", "handoff-escape");
    receive_batch(
        &mut worker,
        &mut device,
        Some(Order {
            attempt: bad_ref,
            origin: "first-mate".to_owned(),
            worker: node,
            profile,
            prompt: "escape".to_owned(),
            instructions: Vec::new(),
            handoff: Some("../escape".to_owned()),
        }),
        Vec::new(),
    )?;
    let refused = wait_for_event(&mut worker, &mut device, 1200)?;
    assert_eq!(
        refused.report.status,
        Status::PreparationFailed { can_retry: false }
    );
    Ok(())
}

async fn sync_once(
    fleet: &mut TestFleet,
    device: &mut Device,
    worker: &mut Worker,
    now_ms: u64,
) -> Result<(), Box<dyn Error>> {
    use orbist_net::Transport as _;
    let poll = worker.poll(device, now_ms)?;
    let coordinator = &mut fleet.coordinator;
    let home_net = &fleet.home;
    let worker_net = &fleet.transport;
    let serve_home = async {
        let mut connection = home_net.accept().await?;
        match orbist_fleet::serve(coordinator, &mut connection, Timestamp(now_ms)).await {
            Ok(()) | Err(orbist_fleet::SessionError::Net(orbist_net::NetError::Closed)) => Ok(()),
            Err(error) => Err(Box::<dyn Error>::from(error)),
        }
    };
    let sync_worker = async {
        let batch = device.sync_work(worker_net, Some(&poll)).await?;
        Ok::<Option<Batch>, Box<dyn Error>>(batch)
    };
    let ((), batch) = tokio::try_join!(serve_home, sync_worker)?;
    if let Some(batch) = batch {
        worker.receive(device, batch)?;
    }
    Ok(())
}

#[cfg(unix)]
fn counting_codex_script(launches_file: &Path) -> String {
    format!(
        "#!/bin/sh\n\
if [ \"$1\" = \"--version\" ]; then\n\
  echo \"codex 0.142.0\"\n\
  exit 0\n\
fi\n\
echo launch >> \"{}\"\n\
read -r _line1\n\
echo '{{\"id\":1,\"result\":{{}}}}'\n\
read -r _line2\n\
read -r _line3\n\
echo '{{\"id\":2,\"result\":{{\"thread\":{{\"id\":\"thread-e2e\"}}}}}}'\n\
read -r _line4\n\
echo '{{\"id\":3,\"result\":{{}}}}'\n\
printf '%s\\n' \"$$\" > worker-proof.txt\n\
echo '{{\"method\":\"thread/tokenUsage/updated\",\"params\":{{\"tokenUsage\":{{\"last\":{{\"totalTokens\":17}}}}}}}}'\n\
echo '{{\"method\":\"item/agentMessage/delta\",\"params\":{{\"delta\":\"e2e completed\"}}}}'\n\
echo '{{\"method\":\"turn/completed\",\"params\":{{\"turn\":{{\"status\":\"completed\"}}}}}}'\n",
        launches_file.display()
    )
}

#[cfg(unix)]
#[tokio::test]
async fn coordinator_dispatch_launches_once_reports_started_to_completed_and_survives_lost_reply_retry()
-> TestResult {
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("repo");
    let repo_id = init_git_repo(&repo)?;
    let launches_file = temp.path().join("launches.log");
    let bin = temp.path().join("bin");
    write_executable(&bin, "codex", &counting_codex_script(&launches_file))?;
    let programs = Programs::confined(bin.as_os_str(), temp.path());
    let state = temp.path().join("worker");

    let profile = Profile {
        project: 52,
        repository: repo_id,
        revision: 1,
        driver: "codex".to_owned(),
        account: "system-codex".to_owned(),
        grants: vec!["read".to_owned()],
    };
    configure(&state, &repo, &profile)?;

    let mut fleet = TestFleet::new(temp.path())?;
    let mut device = fleet.open_device().await?;
    let node = TestFleet::worker_node();
    let mut worker = Worker::open(&state, &programs, &node)?;

    sync_once(&mut fleet, &mut device, &mut worker, 1000).await?;

    let run_ref = attempt("ORB-52-E2E", "1");
    let order = Order {
        attempt: run_ref.clone(),
        origin: "first-mate".to_owned(),
        worker: node,
        profile,
        prompt: "run end to end".to_owned(),
        instructions: Vec::new(),
        handoff: None,
    };
    fleet.coordinator.dispatch_order(order.clone(), &[])?;

    sync_once(&mut fleet, &mut device, &mut worker, 1050).await?;
    assert_eq!(device.executions(), 1);

    fleet.coordinator.dispatch_order(order.clone(), &[])?;
    receive_batch(&mut worker, &mut device, Some(order), Vec::new())?;
    assert_eq!(device.executions(), 1);

    let mut now_ms = 1100;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_started = false;
    let mut saw_completed = false;
    while Instant::now() < deadline {
        sync_once(&mut fleet, &mut device, &mut worker, now_ms).await?;
        if let Some((_, assignment)) = fleet
            .coordinator
            .assignments()
            .find(|(key, _)| *key == &run_ref)
        {
            if let Some(exec) = assignment.execution.as_deref() {
                saw_started |= exec
                    .events
                    .iter()
                    .any(|e| e.report.status == Status::Started);
                saw_completed |= exec
                    .events
                    .iter()
                    .any(|e| e.report.status == Status::Completed);
            }
            if matches!(assignment.state, AttemptState::Completed { .. }) && saw_completed {
                break;
            }
        }
        now_ms += 50;
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert!(saw_started, "coordinator never observed Started");
    assert!(saw_completed, "coordinator never observed Completed");
    let (_, assignment) = fleet
        .coordinator
        .assignments()
        .find(|(key, _)| *key == &run_ref)
        .ok_or("missing assignment")?;
    assert_eq!(
        assignment.state,
        AttemptState::Completed {
            output: "e2e completed".to_owned()
        }
    );
    assert_eq!(fs::read_to_string(&launches_file)?.lines().count(), 1);
    Ok(())
}

#[tokio::test]
async fn a_grant_expiring_during_preparation_refuses_and_reports_the_order() -> TestResult {
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("repo");
    let profile = Profile {
        project: 1,
        repository: init_git_repo(&repo)?,
        revision: 1,
        driver: "codex".into(),
        account: "system-codex".into(),
        grants: vec!["read".into()],
    };
    let bin = temp.path().join("bin");
    let proof = temp.path().join("launches");
    write_executable(&bin, "codex", &counting_codex_script(&proof))?;
    let programs = Programs::confined(bin.as_os_str(), temp.path()).recording();
    let state = temp.path().join("worker");
    configure(&state, &repo, &profile)?;
    let mut fleet = TestFleet::new(temp.path())?;
    let mut device = fleet.open_device().await?;
    let node = TestFleet::worker_node();
    let mut worker = Worker::open(&state, &programs, &node)?;
    worker.launch_time = || {
        static NOW: AtomicU64 = AtomicU64::new(1);
        Ok(NOW.fetch_add(60_000, Ordering::Relaxed))
    };
    let order = Order {
        attempt: attempt("expiry", "1"),
        origin: "first-mate".into(),
        worker: node,
        profile,
        prompt: "must not start".into(),
        instructions: vec![],
        handoff: None,
    };
    receive_batch(&mut worker, &mut device, Some(order.clone()), vec![])?;
    let event = wait_for_event(&mut worker, &mut device, 1000)?;
    assert_eq!(
        event.report.status,
        Status::PreparationFailed { can_retry: false }
    );
    assert_eq!(
        event.report.summary,
        orbist_protocol::Refusal::Revoked.to_string()
    );
    receive_batch(&mut worker, &mut device, Some(order), vec![])?;
    assert_eq!(device.executions(), 0);
    assert!(!proof.exists());
    Ok(())
}
