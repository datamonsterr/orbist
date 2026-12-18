#[cfg(unix)]
mod credentials;
mod moves;

use std::{
    error::Error,
    fs, io,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_engine::{
    desktop::{self, RunState, Setup},
    execution::{self, Cause, CutOff, DriveError, Programs},
    work::repository_identity,
};
use orbist_fleet::checkpoint::{CheckpointError, checkout::Reservation};
use orbist_fleet::{Coordinator, Device, Durable, ReplicaError, exchange};
use orbist_net::{MemoryNetwork, MemoryTransport};
use orbist_protocol::{
    AttemptState, DeviceKey, NodeKey, PeerIdentity, Role, TailnetId, Timestamp,
    workload::{Batch, Order, Profile, Receipt, Transfer},
};
use orbist_remote::control::Status;
use orbist_store::{Change, Record, Scope, Store};

use super::{Lifecycle, Worker, configure};

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn verified_cap_changes_worker_poll_after_restart() -> TestResult {
    use orbist_protocol::control::{SettingKey, SettingValue, Values};
    orbist_trace::skip!("Check actual worker capacity before and after verified installation");
    let temp = tempfile::tempdir()?;
    let data = temp.path();
    let state = data.join("worker");
    let node = NodeKey("studio".into());
    let programs = Programs::none();
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    let mut worker = Worker::open(&state, &programs, &node)?;
    worker.load_device_cap(data)?;
    assert_eq!(worker.poll(&mut device, 1)?.capacity, 1);
    desktop::install_revision(
        data,
        1,
        &Values::from([(SettingKey::Cap, SettingValue::Two)]),
    )?;
    worker.load_device_cap(data)?;
    assert_eq!(worker.poll(&mut device, 2)?.capacity, 2);
    drop(worker);
    let mut worker = Worker::open(&state, &programs, &node)?;
    worker.load_device_cap(data)?;
    assert_eq!(worker.poll(&mut device, 3)?.capacity, 2);
    Ok(())
}

#[test]
fn installed_worker_settings_restrict_native_tools_and_mcp() -> TestResult {
    use orbist_protocol::control::{SettingKey, SettingValue, Values};
    orbist_trace::skip!("Inspect worker launch arguments after verified installation");
    let temp = tempfile::tempdir()?;
    let data = temp.path();
    let state = data.join("worker");
    let profile = Profile {
        project: 7,
        repository: "repo".into(),
        revision: 1,
        driver: "codex".into(),
        account: "system-codex".into(),
        grants: vec!["read".into()],
    };
    let (base, grants) =
        super::runner::prepare_launch(&state, execution::Harness::Codex, &profile)?;
    assert_eq!(grants, profile.grants);
    assert!(
        base.arguments
            .iter()
            .any(|a| a.contains("danger-full-access"))
    );
    desktop::install_revision(
        data,
        1,
        &Values::from([
            (SettingKey::Permission, SettingValue::Ask),
            (SettingKey::Mcp, SettingValue::Disabled),
        ]),
    )?;
    let (launch, grants) =
        super::runner::prepare_launch(&state, execution::Harness::Codex, &profile)?;
    assert_eq!(grants, Vec::<String>::new());
    assert!(launch.arguments.iter().any(|a| a == "mcp_servers={}"));
    assert!(
        launch
            .arguments
            .iter()
            .any(|a| a == r#"approval_policy="on-request""#)
    );
    assert!(
        !launch
            .arguments
            .iter()
            .any(|a| a.contains("danger-full-access"))
    );
    let managed = Profile {
        account: "bob".into(),
        ..profile
    };
    let root = state.join("drivers/bob");
    fs::create_dir_all(&root)?;
    fs::write(
        root.join("config.toml"),
        "[mcp_servers.docs]\ncommand='serve-docs'",
    )?;
    let (launch, _) = super::runner::prepare_launch(&state, execution::Harness::Codex, &managed)?;
    assert!(
        launch
            .arguments
            .iter()
            .any(|a| a == "mcp_servers.docs.enabled=false")
    );
    Ok(())
}

#[test]
fn suspended_worker_reports_blocked() {
    let (_, status, summary, _) = super::classify_outcome(false, Err(DriveError::Suspended));
    assert_eq!(status, Status::Blocked);
    assert!(summary.contains("suspended"));
}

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
  [ -z \"$HOME\" ] || exit 1\n\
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

struct Term(Store, std::sync::Arc<AtomicU64>);

impl orbist_fleet::Durable for Term {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, orbist_fleet::ReplicaError> {
        Ok(self.0.records(scope)?)
    }

    fn lookup(
        &self,
        scope: Scope,
        key: &str,
    ) -> Result<Option<Record>, orbist_fleet::ReplicaError> {
        Ok(self.0.lookup(scope, key)?)
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), orbist_fleet::ReplicaError> {
        Ok(self.0.apply(changes)?)
    }

    fn authority(&self) -> Option<u64> {
        Some(self.1.load(Ordering::Relaxed))
    }
}

struct TestFleet {
    network: MemoryNetwork,
    term: std::sync::Arc<AtomicU64>,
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
        let term = std::sync::Arc::new(AtomicU64::new(0));
        let mut coordinator = Coordinator::restore(
            identity("home"),
            address(1),
            Term(Store::open(&root.join("home.redb"))?, term.clone()),
        )?;
        let offer = coordinator.issue_offer("box", Role::Worker, Timestamp(1000))?;
        Ok(Self {
            network,
            term,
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
    let batch = Batch {
        generation,
        receipt: None,
        order,
        stops,
        transfer: None,
    };
    worker.receive(device, batch.clone())?;
    if worker.awaiting_launch() {
        worker.receive(device, batch)?;
    }
    Ok(())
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
        limits: None,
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
        limits: None,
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
        limits: None,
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
            limits: None,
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
            limits: None,
            handoff: None,
        }),
        vec![first.clone()],
    )?;
    let late_failure = DriveError::CutOff(CutOff {
        cause: Cause::Auth,
        pool: "claude".into(),
        resets_at: None,
    });
    worker.settle_finished(&mut device, &first, false, Err(late_failure))?;
    assert_eq!(worker.runs[&second].lifecycle, super::Lifecycle::Running);
    let pools = &worker.pools;
    assert!(execution::available(pools, "system-claude", "claude", 1)?);
    assert_eq!(execution::held_assignments(pools)?, [] as [String; 0]);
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
    assert_eq!(worker.poll(&mut device, 59_999)?.profiles, []);
    drop(worker);
    let mut worker = Worker::open(&state, &programs, &node)?;
    for at in [40_000, 50_000, 59_999] {
        assert_eq!(worker.poll(&mut device, at)?.profiles, []);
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
        limits: None,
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
    assert_eq!(worker.poll(&mut device, 1200)?.profiles, []);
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
fn counting_blocking_claude_script(launches: &Path) -> String {
    format!(
        "#!/bin/sh\n\
if [ \"$1\" = \"--version\" ]; then\n\
  echo \"claude 1.2.3\"\n\
  exit 0\n\
fi\n\
echo \"$*\" >> \"{}\"\n\
read -r _line1\n\
echo '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"sess-block\"}}'\n\
while read -r _block; do :; done\n",
        launches.display()
    )
}

#[cfg(unix)]
struct CrashLoop {
    _temp: tempfile::TempDir,
    fleet: TestFleet,
    programs: Programs,
    state: PathBuf,
    launches: PathBuf,
    order: Order,
}

#[cfg(unix)]
impl CrashLoop {
    async fn started() -> Result<Self, Box<dyn Error>> {
        let (crash, mut worker, mut device) =
            Self::launched_with(counting_blocking_claude_script).await?;
        crash.await_session(&mut worker, &mut device)?;
        Ok(crash)
    }

    async fn launched_with(
        script: fn(&Path) -> String,
    ) -> Result<(Self, Worker, Device), Box<dyn Error>> {
        let temp = tempfile::tempdir()?;
        let repo = temp.path().join("repo");
        let repo_id = init_git_repo(&repo)?;
        let launches = temp.path().join("launches.log");
        let bin = temp.path().join("bin");
        write_executable(&bin, "claude", &script(&launches))?;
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
        let order = Order {
            attempt: attempt("ORB-52", "crash-1"),
            origin: "first-mate".to_owned(),
            worker: node,
            profile,
            prompt: "interrupted".to_owned(),
            instructions: Vec::new(),
            limits: None,
            handoff: None,
        };
        receive_batch(&mut worker, &mut device, Some(order.clone()), Vec::new())?;
        let started = wait_for_event(&mut worker, &mut device, 1000)?;
        assert_eq!(started.report.status, Status::Started);
        let crash = Self {
            _temp: temp,
            fleet,
            programs,
            state,
            launches,
            order,
        };
        Ok((crash, worker, device))
    }

    fn await_session(&self, worker: &mut Worker, device: &mut Device) -> TestResult {
        let deadline = Instant::now() + Duration::from_secs(5);
        while worker.runs[&self.order.attempt].session.as_deref() != Some("sess-block") {
            if Instant::now() > deadline {
                return Err("the driver never reported its session".into());
            }
            worker.poll(device, 1500)?;
            thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }

    fn launches(&self) -> Result<Vec<String>, Box<dyn Error>> {
        Ok(fs::read_to_string(&self.launches)?
            .lines()
            .map(str::to_owned)
            .collect())
    }

    fn launched(&self, count: usize) -> Result<Vec<String>, Box<dyn Error>> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.launches()?.len() < count && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(25));
        }
        thread::sleep(Duration::from_millis(100));
        let launches = self.launches()?;
        assert_eq!(launches.len(), count, "{launches:?}");
        Ok(launches)
    }

    fn restart_offline(&self) -> Result<(Device, Worker), Box<dyn Error>> {
        let mut device = Device::persistent(
            DeviceKey::from_secret(&[7; 32]),
            Role::Worker,
            Store::open(&self.fleet.ledger)?,
        )?;
        device.accept_offer(self.fleet.offer.clone());
        let worker = Worker::open(&self.state, &self.programs, &TestFleet::worker_node())?;
        Ok((device, worker))
    }

    async fn restart(&mut self) -> Result<(Device, Worker), Box<dyn Error>> {
        let mut device = self.fleet.open_device().await?;
        let mut worker = Worker::open(&self.state, &self.programs, &TestFleet::worker_node())?;
        worker.poll(&mut device, 2000)?;
        Ok((device, worker))
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn worker_suspend_copy_recovers_fresh_edits() -> TestResult {
    let (crash, mut worker, mut device) =
        CrashLoop::launched_with(counting_blocking_claude_script).await?;
    crash.await_session(&mut worker, &mut device)?;
    let root = worker.runs[&crash.order.attempt]
        .workspace
        .as_ref()
        .ok_or("no workspace")?;
    let start = Instant::now();
    fs::write(root.join("fresh.txt"), "before sleep")?;
    Worker::before_sleep(&crash.state)?;
    assert!(start.elapsed() < Duration::from_secs(10));
    let store = Store::open(&crash.state.join("checkpoints.redb"))?;
    let point = orbist_fleet::Checkpoint::latest(&store, &crash.order.attempt.attempt_id)?
        .ok_or("missing copy")?;
    assert_eq!(
        point.evidence.provider_session.as_deref(),
        Some("sess-block")
    );
    let copy = crash.state.join("restored");
    orbist_fleet::restore(&store, &point, &copy)?;
    assert_eq!(fs::read_to_string(copy.join("fresh.txt"))?, "before sleep");
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_restarted_worker_resumes_its_run_once_despite_repeated_delivery() -> TestResult {
    let mut crash = CrashLoop::started().await?;
    let (mut device, mut worker) = crash.restart().await?;
    let launches = crash.launched(2)?;
    assert!(!launches[0].contains("--resume"));
    assert!(launches[1].contains("--resume sess-block"));
    let run = &worker.runs[&crash.order.attempt];
    assert_eq!(run.recoveries, 1);
    assert_eq!(run.lifecycle, Lifecycle::Running);
    assert!(matches!(
        device.attempt(&crash.order.attempt),
        Some(AttemptState::Running)
    ));
    for now in [2100, 2200, 2300] {
        receive_batch(
            &mut worker,
            &mut device,
            Some(crash.order.clone()),
            Vec::new(),
        )?;
        worker.poll(&mut device, now)?;
    }
    crash.launched(2)?;
    assert_eq!(device.executions(), 0);
    let summaries: Vec<String> = worker.runs[&crash.order.attempt]
        .control
        .pending()
        .iter()
        .map(|report| report.summary.clone())
        .collect();
    assert!(
        summaries
            .iter()
            .any(|summary| summary.starts_with("resumed after worker restart (1 of 3")),
        "{summaries:?}"
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_worker_crash_loop_stops_resuming_after_three_recoveries() -> TestResult {
    let mut crash = CrashLoop::started().await?;
    for recovery in 1..=3_u8 {
        let (mut device, mut worker) = crash.restart().await?;
        assert_eq!(worker.runs[&crash.order.attempt].recoveries, recovery);
        crash.launched(usize::from(recovery) + 1)?;
        crash.await_session(&mut worker, &mut device)?;
    }
    let (mut device, mut worker) = crash.restart().await?;
    crash.launched(4)?;
    let run = &worker.runs[&crash.order.attempt];
    assert_eq!(run.recoveries, 3);
    assert_eq!(run.lifecycle, Lifecycle::Finished);
    assert!(
        run.control
            .pending()
            .iter()
            .any(|report| report.status == Status::Failed)
    );
    assert!(matches!(
        device.attempt(&crash.order.attempt),
        Some(AttemptState::Failed { .. })
    ));
    assert_eq!(worker.pools.records(Scope::Approvals)?.len(), 0);
    receive_batch(
        &mut worker,
        &mut device,
        Some(crash.order.clone()),
        Vec::new(),
    )?;
    drop(worker);
    drop(device);
    for _ in 0..2 {
        let (mut device, mut worker) = crash.restart().await?;
        receive_batch(
            &mut worker,
            &mut device,
            Some(crash.order.clone()),
            Vec::new(),
        )?;
        assert_eq!(device.executions(), 0);
    }
    crash.launched(4)?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_worker_restarted_offline_waits_for_authority_then_fails_its_run() -> TestResult {
    let crash = CrashLoop::started().await?;
    let (mut device, mut worker) = crash.restart_offline()?;
    assert_eq!(device.authenticated_generation(), None);
    for now in [2000, 30_000, 61_999] {
        worker.poll(&mut device, now)?;
        assert_eq!(
            worker.runs[&crash.order.attempt].lifecycle,
            Lifecycle::Running
        );
    }
    worker.poll(&mut device, 62_000)?;
    let run = &worker.runs[&crash.order.attempt];
    assert_eq!(run.lifecycle, Lifecycle::Finished);
    assert_eq!(run.recoveries, 0);
    assert!(
        run.control
            .pending()
            .iter()
            .any(|report| report.status == Status::Failed)
    );
    crash.launched(1)?;
    Ok(())
}

#[cfg(unix)]
fn sessionless_claude_script(launches: &Path) -> String {
    format!(
        "#!/bin/sh\n\
if [ \"$1\" = \"--version\" ]; then\n\
  echo \"claude 1.2.3\"\n\
  exit 0\n\
fi\n\
echo \"$*\" >> \"{}\"\n\
while read -r _block; do :; done\n",
        launches.display()
    )
}

#[cfg(unix)]
#[tokio::test]
async fn a_restarted_run_without_a_session_fails_instead_of_relaunching() -> TestResult {
    let (mut crash, worker, device) = CrashLoop::launched_with(sessionless_claude_script).await?;
    crash.launched(1)?;
    drop((worker, device));
    let (device, worker) = crash.restart().await?;
    let run = &worker.runs[&crash.order.attempt];
    assert_eq!(run.session, None);
    assert_eq!(run.recoveries, 0);
    assert_eq!(run.lifecycle, Lifecycle::Finished);
    let summaries: Vec<(Status, String)> = run
        .control
        .pending()
        .iter()
        .map(|report| (report.status, report.summary.clone()))
        .collect();
    assert!(
        summaries
            .iter()
            .any(|(status, summary)| *status == Status::Failed
                && summary == "worker restarted before run completed"),
        "{summaries:?}"
    );
    assert!(
        !summaries
            .iter()
            .any(|(_, summary)| summary.starts_with("resumed")),
        "{summaries:?}"
    );
    assert!(matches!(
        device.attempt(&crash.order.attempt),
        Some(AttemptState::Failed { .. })
    ));
    crash.launched(1)?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_restart_after_coordinator_failover_fails_the_run_without_relaunching() -> TestResult {
    let mut crash = CrashLoop::started().await?;
    crash.fleet.term.store(1, Ordering::Relaxed);
    let (device, worker) = crash.restart().await?;
    assert_eq!(device.authenticated_generation(), Some(1));
    let run = &worker.runs[&crash.order.attempt];
    assert_eq!(run.recoveries, 0);
    assert_eq!(run.lifecycle, Lifecycle::Finished);
    assert!(
        run.control
            .pending()
            .iter()
            .any(|report| report.status == Status::Failed
                && report.summary == "worker restarted before run completed")
    );
    assert!(matches!(
        device.attempt(&crash.order.attempt),
        Some(AttemptState::Failed { .. })
    ));
    crash.launched(1)?;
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
            limits: None,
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
            limits: None,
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
    let poll = worker.poll(device, now_ms)?;
    sync_poll(fleet, device, worker, poll).await
}

async fn sync_poll(
    fleet: &mut TestFleet,
    device: &mut Device,
    worker: &mut Worker,
    poll: super::Poll,
) -> TestResult {
    use orbist_net::Transport as _;
    let now_ms = poll.observed_ms;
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
        limits: None,
        handoff: None,
    };
    fleet.coordinator.dispatch_order(order.clone(), &[])?;

    sync_once(&mut fleet, &mut device, &mut worker, 1050).await?;
    assert!(worker.awaiting_launch());
    assert_eq!(device.executions(), 0);
    sync_once(&mut fleet, &mut device, &mut worker, 1060).await?;
    assert_eq!(device.executions(), 1);

    fleet.term.store(1, Ordering::Relaxed);
    worker.max_concurrent = 0;
    for time in [1070, 1080] {
        let mut poll = worker.poll(&mut device, time)?;
        poll.event = None;
        assert_eq!(poll.capacity, 0);
        sync_poll(&mut fleet, &mut device, &mut worker, poll).await?;
    }
    assert_eq!(device.authenticated_generation(), Some(1));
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
    assert_eq!(worker.pools.records(Scope::Approvals)?, []);
    Ok(())
}

async fn offered_order(root: &Path) -> Result<(TestFleet, Device, Worker, Order), Box<dyn Error>> {
    let repo = root.join("repo");
    let profile = Profile {
        project: 1,
        repository: init_git_repo(&repo)?,
        revision: 1,
        driver: "codex".into(),
        account: "system-codex".into(),
        grants: vec!["read".into()],
    };
    let bin = root.join("bin");
    write_executable(
        &bin,
        "codex",
        &counting_codex_script(&root.join("launches")),
    )?;
    let programs = Programs::confined(bin.as_os_str(), root);
    let state = root.join("worker");
    configure(&state, &repo, &profile)?;
    let mut fleet = TestFleet::new(root)?;
    let mut device = fleet.open_device().await?;
    let node = TestFleet::worker_node();
    let mut worker = Worker::open(&state, &programs, &node)?;
    sync_once(&mut fleet, &mut device, &mut worker, 1000).await?;
    let order = Order {
        attempt: attempt("child", "1"),
        origin: "parent".into(),
        worker: node,
        profile,
        prompt: "run".into(),
        instructions: vec![],
        limits: None,
        handoff: None,
    };
    let put = |key: String, value| {
        Change::Put(Record {
            scope: Scope::Engine,
            key,
            updated_at: 0,
            value,
        })
    };
    let grant = serde_json::json!({"pin":"abc", "grant":"initial"});
    fleet.coordinator.commit_with(
        None,
        &[
            put(Coordinator::caller_key("child"), grant.clone()),
            put("phone/device/abc".into(), grant),
            put(
                "desktop/origin/child".into(),
                serde_json::json!({"parent":"parent", "grants":[]}),
            ),
        ],
    )?;
    Ok((fleet, device, worker, order))
}

#[tokio::test]
async fn slow_preparation_gets_fresh_authority_before_launch() -> TestResult {
    static NOW: AtomicU64 = AtomicU64::new(1);
    let temp = tempfile::tempdir()?;
    let (mut fleet, mut device, mut worker, mut order) = offered_order(temp.path()).await?;
    worker.launch_time = || Ok(NOW.load(Ordering::Relaxed));
    worker.handoff = |root, _, _, _| {
        NOW.fetch_add(20_000, Ordering::Relaxed);
        Ok(root.to_owned())
    };
    order.handoff = Some("handoff-1".into());
    fleet.coordinator.dispatch_order(order, &[])?;
    sync_once(&mut fleet, &mut device, &mut worker, 1010).await?;
    assert_eq!(device.executions(), 0);
    assert_eq!(worker.pools.records(Scope::Approvals)?, []);
    sync_once(&mut fleet, &mut device, &mut worker, 21_010).await?;
    assert_eq!(device.executions(), 1);
    assert_eq!(
        wait_for_event(&mut worker, &mut device, 21_020)?
            .report
            .status,
        Status::Started
    );
    Ok(())
}

#[tokio::test]
async fn an_expired_launch_after_confirmation_is_settled_and_released() -> TestResult {
    static NOW: AtomicU64 = AtomicU64::new(1);
    let temp = tempfile::tempdir()?;
    let (mut fleet, mut device, mut worker, order) = offered_order(temp.path()).await?;
    worker.launch_time = || Ok(NOW.fetch_add(20_000, Ordering::Relaxed));
    fleet.coordinator.dispatch_order(order.clone(), &[])?;
    for at in [1010, 1020] {
        sync_once(&mut fleet, &mut device, &mut worker, at).await?;
    }
    assert_eq!(
        wait_for_event(&mut worker, &mut device, 1030)?
            .report
            .status,
        Status::PreparationFailed { can_retry: false }
    );
    assert_eq!(worker.pools.records(Scope::Approvals)?, []);
    receive_batch(&mut worker, &mut device, Some(order), Vec::new())?;
    assert_eq!(device.executions(), 0);
    assert!(!temp.path().join("launches").exists());
    Ok(())
}

fn revoke_phone(home: &mut Coordinator) -> TestResult {
    home.commit_with(
        None,
        &[Change::Delete {
            scope: Scope::Engine,
            key: "phone/device/abc".into(),
        }],
    )?;
    Ok(())
}

#[tokio::test]
async fn revocation_between_offer_and_launch_withdraws_the_prepared_order() -> TestResult {
    let temp = tempfile::tempdir()?;
    let (mut fleet, mut device, mut worker, order) = offered_order(temp.path()).await?;
    fleet.coordinator.dispatch_order(order.clone(), &[])?;
    sync_once(&mut fleet, &mut device, &mut worker, 1010).await?;
    assert!(worker.awaiting_launch());
    revoke_phone(&mut fleet.coordinator)?;
    sync_once(&mut fleet, &mut device, &mut worker, 1020).await?;
    assert!(!worker.awaiting_launch());
    assert_eq!(device.executions(), 0);
    assert!(!temp.path().join("launches").exists());
    assert_eq!(
        wait_for_event(&mut worker, &mut device, 1030)?
            .report
            .status,
        Status::PreparationFailed { can_retry: false }
    );
    sync_once(&mut fleet, &mut device, &mut worker, 1040).await?;
    assert!(
        fleet
            .coordinator
            .assignment(&order.attempt)
            .ok_or("missing order")?
            .state
            .is_final()
    );
    Ok(())
}

#[tokio::test]
async fn revoking_a_running_worker_stops_it_once_despite_repeated_polls() -> TestResult {
    stop_disconnected_worker(true).await
}

#[tokio::test]
async fn offline_stop_survives_home_restart_and_repeated_delivery() -> TestResult {
    stop_disconnected_worker(false).await
}

async fn stop_disconnected_worker(revoke: bool) -> TestResult {
    let temp = tempfile::tempdir()?;
    let (mut fleet, mut device, mut worker, order) = offered_order(temp.path()).await?;
    write_executable(
        &temp.path().join("bin"),
        "codex",
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo codex; exit 0; fi
read -r init
echo '{"id":1,"result":{}}'
while read -r request; do :; done
"#,
    )?;
    fleet.coordinator.dispatch_order(order.clone(), &[])?;
    for time in [1010, 1020, 1030] {
        sync_once(&mut fleet, &mut device, &mut worker, time).await?;
    }
    let id = &order.attempt;
    assert_eq!(device.attempt(id), Some(&AttemptState::Running));
    let home = &mut fleet.coordinator;
    if revoke {
        home.replace_phone(
            "abc",
            &[Change::Delete {
                scope: Scope::Engine,
                key: "phone/device/abc".into(),
            }],
        )?;
    } else {
        home.stop_order(id)?;
    }
    *home = Coordinator::new(identity("home"), address(1));
    *home = Coordinator::restore(
        identity("home"),
        address(1),
        Term(
            Store::open(&temp.path().join("home.redb"))?,
            fleet.term.clone(),
        ),
    )?;
    assert!(
        home.assignment(id)
            .and_then(|a| a.execution.as_ref())
            .is_some_and(|exec| exec.stop_requested)
    );
    for time in [1040, 1050] {
        let mut poll = worker.poll(&mut device, time)?;
        poll.event = None;
        sync_poll(&mut fleet, &mut device, &mut worker, poll).await?;
    }
    assert_eq!(
        wait_for_event(&mut worker, &mut device, 1060)?
            .report
            .status,
        Status::Cancelled
    );
    sync_once(&mut fleet, &mut device, &mut worker, 1070).await?;
    assert!(worker.poll(&mut device, 1080)?.event.is_none());
    assert_eq!(worker.pools.records(Scope::Approvals)?, []);
    assert_eq!(device.executions(), 1);
    Ok(())
}

#[tokio::test]
async fn revoked_child_settles_once_without_a_parent_message_or_wake() -> TestResult {
    let temp = tempfile::tempdir()?;
    let (mut fleet, mut device, mut worker, order) = offered_order(temp.path()).await?;
    fleet.coordinator.dispatch_order(order.clone(), &[])?;
    for time in [1010, 1020, 1030] {
        sync_once(&mut fleet, &mut device, &mut worker, time).await?;
    }
    assert_eq!(
        wait_for_event(&mut worker, &mut device, 1040)?
            .report
            .status,
        Status::Completed
    );
    sync_once(&mut fleet, &mut device, &mut worker, 1050).await?;
    revoke_phone(&mut fleet.coordinator)?;
    assert_revoked_child(&mut fleet.coordinator, &order.attempt, &worker, temp.path())
}

#[tokio::test]
async fn an_unoffered_revoked_child_settles_without_a_worker_event() -> TestResult {
    let temp = tempfile::tempdir()?;
    let (mut fleet, device, worker, order) = offered_order(temp.path()).await?;
    let home = &mut fleet.coordinator;
    home.dispatch_order(order.clone(), &[])?;
    crate::phone::remove(home, "abc")?;
    assert_eq!(device.executions(), 0);
    assert_revoked_child(home, &order.attempt, &worker, temp.path())
}

fn assert_revoked_child(
    home: &mut Coordinator,
    attempt: &AttemptRef,
    worker: &Worker,
    data: &Path,
) -> TestResult {
    for _ in 0..2 {
        assert!(
            desktop::prepare_runs(
                home,
                Setup {
                    data,
                    programs: &worker.programs
                }
            )?
            .is_empty()
        );
    }
    let assignment = home.assignment(attempt).ok_or("missing assignment")?;
    assert_eq!(
        assignment.state,
        AttemptState::Failed {
            reason: "caller revoked".into()
        }
    );
    assert!(
        assignment
            .execution
            .as_ref()
            .is_some_and(|exec| exec.parent_notified)
    );
    let runs = desktop::runs(home)?;
    assert_eq!(runs[0].state, RunState::Failed);
    assert_eq!(runs[0].detail, "caller revoked");
    let turns = desktop::turns(home, "child")?;
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].message, "caller revoked");
    assert!(
        !home
            .records(Scope::Engine)?
            .iter()
            .any(|r| r.key.starts_with("inbox/") || r.key.starts_with("desktop/wake/"))
    );
    Ok(())
}

#[tokio::test]
async fn withheld_transfer_reply_survives_until_confirmation() -> TestResult {
    let temp = tempfile::tempdir()?;
    let (mut fleet, mut device, mut worker, order) = offered_order(temp.path()).await?;
    let id = "12345678-1234-4234-8234-123456789abc".to_owned();
    let movement = orbist_fleet::transfer::Move {
        id: id.clone(),
        source: attempt("child", "0"),
        from: NodeKey("source".into()),
        successor: order,
        stage: orbist_fleet::transfer::Stage::Probe,
        manifest: None,
        changes: vec![],
        revision: String::new(),
    };
    movement.save(&mut fleet.coordinator)?;
    sync_once(&mut fleet, &mut device, &mut worker, 1005).await?;
    let mut stale = worker.poll(&mut device, 1010)?;
    let reply = stale.transfer.clone();
    let Some(Transfer::Have {
        id: reply_id,
        commits,
    }) = &reply
    else {
        return Err("missing response to the coordinator's probe".into());
    };
    assert_eq!(reply_id, &id);
    stale.generation += 1;
    sync_poll(&mut fleet, &mut device, &mut worker, stale).await?;
    assert_eq!(worker.poll(&mut device, 1020)?.transfer, reply);
    let generation = device
        .authenticated_generation()
        .ok_or("not authenticated")?;
    worker.receive(
        &mut device,
        Batch {
            generation,
            receipt: None,
            order: None,
            stops: vec![],
            transfer: Some(Transfer::Confirmed {
                id: "12345678-1234-4234-8234-123456789def".into(),
            }),
        },
    )?;
    assert_eq!(worker.poll(&mut device, 1025)?.transfer, reply);
    sync_once(&mut fleet, &mut device, &mut worker, 1030).await?;
    assert!(worker.poll(&mut device, 1040)?.transfer.is_none());
    assert_eq!(
        orbist_fleet::transfer::Move::list(&fleet.coordinator)?[0].stage,
        orbist_fleet::transfer::Stage::Export(commits.clone())
    );
    Ok(())
}

struct Journal(Store, Arc<AtomicBool>);
impl Durable for Journal {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        Ok(self.0.records(scope)?)
    }

    fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
        Ok(self.0.lookup(scope, key)?)
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        Ok(self.0.apply(changes)?)
    }

    fn authority(&self) -> Option<u64> {
        self.1.load(Ordering::Relaxed).then_some(1)
    }
}

#[tokio::test]
async fn transient_authority_errors_hold_a_successful_report_until_recovery() -> TestResult {
    use crate::service::{Report, Service};
    use orbist_domain::projects::NavigationTarget;
    use orbist_protocol::{Capture, Refusal, RequestId};

    let root = tempfile::tempdir()?;
    let bin = root.path().join("bin");
    write_executable(&bin, "codex", fake_codex_script())?;
    let leader = Arc::new(AtomicBool::new(true));
    let store = Store::open(&root.path().join("home.redb"))?;
    let mut home =
        Coordinator::restore(identity("home"), address(1), Journal(store, leader.clone()))?;
    let (mut service, mut reports) = Service::start(
        &mut home,
        root.path().to_owned(),
        Programs::confined(bin.as_os_str(), root.path()),
        execution::ToolServer {
            program: "true".into(),
            arguments: vec![],
        },
        crate::staged::Batch::default(),
        crate::CloudRuntime::default(),
    )?;
    let command = orbist_protocol::Command::Ask {
        request: RequestId("transient".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("run".into()),
    };
    let task = orbist_engine::work::submit(&mut home, "local", &command)?
        .ok_or("missing task")?
        .task
        .0;
    desktop::queue_run(&mut home, &task)?;
    service.advance(&mut home);
    let report = loop {
        let report = tokio::time::timeout(Duration::from_secs(10), reports.recv())
            .await?
            .ok_or("missing report")?;
        if matches!(report, Report::Done(..)) {
            break report;
        }
        service.take(&mut home, report);
    };
    assert!(matches!(report, Report::Done(_, _, Ok(_), _)));
    leader.store(false, Ordering::Relaxed);
    assert_eq!(home.check_caller(&task), Err(Refusal::StaleGeneration));
    service.take(&mut home, report);
    assert_eq!(desktop::runs(&home)?[0].state, RunState::Working);
    leader.store(true, Ordering::Relaxed);
    let key = Coordinator::caller_key(&task);
    home.commit_with(
        None,
        &[Change::Put(Record {
            scope: Scope::Engine,
            key: key.clone(),
            updated_at: 0,
            value: serde_json::Value::Null,
        })],
    )?;
    assert_eq!(home.check_caller(&task), Err(Refusal::StorageUnavailable));
    service.advance(&mut home);
    assert_eq!(desktop::runs(&home)?[0].state, RunState::Working);
    home.commit_with(
        None,
        &[Change::Delete {
            scope: Scope::Engine,
            key,
        }],
    )?;
    service.advance(&mut home);
    assert_eq!(desktop::runs(&home)?[0].state, RunState::Done);
    assert_eq!(desktop::turns(&home, &task)?.len(), 1);
    Ok(())
}

#[test]
fn vault_value_is_removed_from_worker_output_and_report() -> TestResult {
    use execution::{DeviceVault, Vault};
    let dir = tempfile::tempdir()?;
    let vault = DeviceVault::new(dir.path());
    let canary = "peach-iris-84036";
    vault.store("worker-canary", &canary.into())?;
    vault.protect_output()?;
    let (state, status, report, _) = super::classify_outcome(
        false,
        Ok(execution::Turn {
            session: "test".into(),
            reply: format!("stdout {canary}"),
            tokens: 1,
        }),
    );
    assert_eq!(status, Status::Completed);
    assert_eq!(report, "stdout [masked]");
    assert_eq!(state, AttemptState::Completed { output: report });
    vault.remove("worker-canary")?;
    Ok(())
}

#[test]
fn verified_diagnostics_controls_worker_health_trace() -> TestResult {
    use orbist_protocol::control::{SettingKey, SettingValue};
    orbist_trace::skip!("Check emitted worker events without logging host data");
    let temp = tempfile::tempdir()?;
    let data = temp.path();
    let mut fleet = TestFleet::new(data)?;
    let node = TestFleet::worker_node();
    let mut worker = Worker::open(&data.join("worker"), &Programs::none(), &node)?;
    for (base, value, expected) in [
        (0, SettingValue::Quiet, false),
        (1, SettingValue::Normal, true),
    ] {
        let edit = fleet
            .coordinator
            .edit_device(&node, SettingKey::Diagnostics, value, base)?;
        desktop::install_revision(data, edit.desired, &edit.values)?;
        worker.load_device_cap(data)?;
        let mut events = orbist_trace::subscribe();
        worker.trace_health(123_456_789);
        let mut found = false;
        while let Ok(event) = events.try_recv() {
            found |=
                event["event"] == "worker.health" && event["fields"]["free_mib"] == 123_456_789;
        }
        assert_eq!(found, expected);
    }
    Ok(())
}
