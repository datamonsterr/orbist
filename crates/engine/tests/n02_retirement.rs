use std::{error::Error, net::SocketAddr, path::Path};

use orbist_cloud::{Custody, Id, PrivateKey};
use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_engine::{
    desktop::Journal,
    execution::{self, Context, LeaseError, Preset},
    personal_cloud::{
        BlockerKind, FleetProfile, MAX_RETIRE_WAIT_SECS, RetirementError, RetirementMode,
        RetirementOptions, RetirementStage, RetirementState, StageStatus, abort_retirement,
        emergency_revoke_machine, emergency_revoke_receipt, is_machine_forgotten, list_retirements,
        preview_retirement, retire_machine, retirement_status, revoke_cloud_device,
    },
};
use orbist_fleet::{Coordinator, Device, Liveness, SessionError, Topology, exchange};
use orbist_net::MemoryNetwork;
use orbist_protocol::{DeviceKey, NodeKey, PeerIdentity, Refusal, Role, TailnetId, Timestamp};
use orbist_store::Store;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn peer_identity(name: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId("team".to_owned()),
        device_name: name.to_owned(),
    }
}

fn open_coordinator(dir: &Path) -> Result<Coordinator, Box<dyn Error>> {
    let store = Store::open(&dir.join("orbist.redb"))?;
    let home_address: SocketAddr = ([100, 64, 0, 1], 4100).into();
    Ok(Coordinator::restore(
        peer_identity("home"),
        home_address,
        store,
    )?)
}

async fn sync_worker(
    home: &mut Coordinator,
    name: &str,
    device: &mut Device,
    now: Timestamp,
) -> Result<(), SessionError> {
    let network = MemoryNetwork::new();
    let home_address: SocketAddr = ([100, 64, 0, 1], 4100).into();
    let worker_address: SocketAddr = ([100, 64, 0, 9], 4100).into();
    let home_transport = network.bind(home.identity().clone(), home_address);
    let worker_transport = network.bind(peer_identity(name), worker_address);
    exchange(home, &home_transport, device, &worker_transport, now).await
}

async fn enroll_worker(
    home: &mut Coordinator,
    name: &str,
) -> Result<(NodeKey, Device), Box<dyn Error>> {
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    let offer = home.issue_offer(name, Role::Worker, Timestamp(1_000_000))?;
    device.accept_offer(offer);
    sync_worker(home, name, &mut device, Timestamp(10)).await?;
    Ok((peer_identity(name).node_key, device))
}

async fn finish_attempt(
    home: &mut Coordinator,
    name: &str,
    device: &mut Device,
    attempt: &AttemptRef,
) -> TestResult {
    sync_worker(home, name, device, Timestamp(50)).await?;
    device
        .complete(attempt, "done")
        .ok_or("attempt not running")?;
    sync_worker(home, name, device, Timestamp(60)).await?;
    Ok(())
}

fn voter_profile(voters: &[&str]) -> FleetProfile {
    FleetProfile {
        topology: Some(Topology {
            data_voters: voters.iter().map(|v| (*v).to_owned()).collect(),
            witness: Some("judge".to_owned()),
        }),
        ..FleetProfile::default()
    }
}

#[tokio::test(flavor = "current_thread")]
async fn preview_and_dry_run_surface_concrete_blockers_without_mutating() -> TestResult {
    let dir = TempDir::new()?;
    let mut home = open_coordinator(dir.path())?;
    let (worker, _) = enroll_worker(&mut home, "worker-b").await?;

    let attempt = AttemptRef {
        task_id: TaskId("task-1".to_owned()),
        attempt_id: AttemptId("1".to_owned()),
    };
    home.assign(&worker, attempt)?;
    execution::set_context(
        &mut Journal(&mut home),
        "task-1",
        "worker-b",
        Context {
            authorized: true,
            local_files: true,
        },
    )?;
    let _ = execution::import_login(
        &mut Journal(&mut home),
        "acct-alpha",
        "openai",
        "worker-b",
        "user",
    )?;

    let profile = FleetProfile {
        unique_edits: 1,
        undelivered_reports: 2,
        schedules: 1,
        ..voter_profile(&["home", "worker-b"])
    };

    let preview = preview_retirement(&home, &worker, &profile)?;
    assert_eq!(preview.active_runs, 1);
    assert_eq!(preview.undelivered_reports, 2);
    assert_eq!(preview.unique_edits, 2);
    assert_eq!(preview.account_leases, 1);
    assert_eq!(preview.schedules, 1);
    assert_eq!(preview.voter_roles, 1);

    let planned = retire_machine(
        &mut home,
        &worker,
        RetirementOptions::default(),
        &profile,
        true,
        100,
    )?;
    assert_eq!(planned.state, RetirementState::Planned);
    assert!(planned.dry_run);
    assert_eq!(
        planned
            .blockers()
            .into_iter()
            .map(|b| b.kind)
            .collect::<Vec<_>>(),
        vec![
            BlockerKind::ActiveRuns,
            BlockerKind::UndeliveredReports,
            BlockerKind::UniqueEdits,
            BlockerKind::AccountLeases,
            BlockerKind::Schedules,
            BlockerKind::VoterRoles,
        ]
    );
    assert!(retirement_status(&home, &worker)?.is_none());
    assert_ne!(
        execution::capacity(&Journal(&mut home), "worker-b")?.preset,
        Preset::Paused
    );
    Ok(())
}

async fn setup_waiting_retirement(
    dir: &Path,
) -> Result<(NodeKey, Device, AttemptRef), Box<dyn Error>> {
    let mut home = open_coordinator(dir)?;
    let (worker, mut device) = enroll_worker(&mut home, "worker-b").await?;
    let _ = enroll_worker(&mut home, "worker-c").await?;

    let attempt = AttemptRef {
        task_id: TaskId("task-run".to_owned()),
        attempt_id: AttemptId("1".to_owned()),
    };
    home.assign(&worker, attempt.clone())?;
    sync_worker(&mut home, "worker-b", &mut device, Timestamp(20)).await?;
    let _ = execution::import_login(
        &mut Journal(&mut home),
        "acct-portable",
        "anthropic",
        "worker-b",
        "user",
    )?;

    let waiting = retire_machine(
        &mut home,
        &worker,
        RetirementOptions::default(),
        &voter_profile(&["home", "worker-b"]),
        false,
        1_000,
    )?;
    assert_eq!(waiting.state, RetirementState::Waiting);
    assert_eq!(
        waiting.stage(RetirementStage::Drain).map(|s| s.status),
        Some(StageStatus::Done)
    );
    assert_eq!(
        waiting.stage(RetirementStage::WaitRuns).map(|s| s.status),
        Some(StageStatus::Waiting)
    );
    assert_eq!(
        execution::capacity(&Journal(&mut home), "worker-b")?.preset,
        Preset::Paused
    );
    Ok((worker, device, attempt))
}

#[tokio::test(flavor = "current_thread")]
async fn graceful_retirement_pauses_resumes_across_restart_and_is_idempotent() -> TestResult {
    let dir = TempDir::new()?;
    let host_marker = dir.path().join("host-workspace-file.txt");
    std::fs::write(&host_marker, b"keep-local-data")?;
    let (worker, mut device, attempt) = setup_waiting_retirement(dir.path()).await?;

    let mut restarted = open_coordinator(dir.path())?;
    let persisted = retirement_status(&restarted, &worker)?
        .ok_or("expected persisted retirement after restart")?;
    assert_eq!(persisted.state, RetirementState::Waiting);

    let changed = RetirementOptions {
        mode: RetirementMode::FailIfBusy,
        ..RetirementOptions::default()
    };
    assert!(matches!(
        retire_machine(&mut restarted, &worker, changed, &FleetProfile::default(), false, 1_500),
        Err(RetirementError::Refused(ref r)) if r.reason == "options_changed"
    ));

    finish_attempt(&mut restarted, "worker-b", &mut device, &attempt).await?;
    let waiting_deps = retire_machine(
        &mut restarted,
        &worker,
        RetirementOptions::default(),
        &voter_profile(&["home", "worker-b"]),
        false,
        2_000,
    )?;
    assert_eq!(waiting_deps.state, RetirementState::Waiting);
    assert_eq!(
        waiting_deps
            .stage(RetirementStage::Drain)
            .map(|s| s.attempts),
        Some(1)
    );
    assert_eq!(
        waiting_deps
            .stage(RetirementStage::WaitRuns)
            .map(|s| s.status),
        Some(StageStatus::Done)
    );
    assert_eq!(
        waiting_deps
            .stage(RetirementStage::ResolveDependencies)
            .map(|s| s.status),
        Some(StageStatus::Waiting)
    );

    let _ =
        execution::transfer_lease(&mut Journal(&mut restarted), "acct-portable", "worker-c", 1)?;
    let cleared = voter_profile(&["home", "worker-c"]);
    let done = retire_machine(
        &mut restarted,
        &worker,
        RetirementOptions::default(),
        &cleared,
        false,
        3_000,
    )?;
    assert_eq!(done.state, RetirementState::Done);
    assert_eq!(
        restarted
            .status(&worker, Timestamp(3_000))
            .map(|s| s.liveness),
        Some(Liveness::Revoked)
    );
    assert_eq!(
        restarted.confirms(&peer_identity("worker-b")),
        Err(Refusal::Revoked)
    );
    assert!(matches!(
        execution::transfer_lease(&mut Journal(&mut restarted), "acct-portable", "worker-b", 2),
        Err(LeaseError::Revoked)
    ));
    assert!(is_machine_forgotten(&restarted, &worker)?);
    assert_eq!(std::fs::read(&host_marker)?, b"keep-local-data");

    let repeated = retire_machine(
        &mut restarted,
        &worker,
        RetirementOptions::default(),
        &cleared,
        false,
        4_000,
    )?;
    assert_eq!(repeated.state, RetirementState::Done);
    assert_eq!(
        repeated
            .stage(RetirementStage::RevokeTrust)
            .map(|s| s.attempts),
        Some(1)
    );
    assert_eq!(list_retirements(&restarted)?.len(), 1);
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn emergency_revocation_is_immediate_for_lost_device_despite_blockers() -> TestResult {
    let dir = TempDir::new()?;
    let host_marker = dir.path().join("do-not-wipe.txt");
    std::fs::write(&host_marker, b"untouched")?;

    let (worker, mut device) = {
        let mut home = open_coordinator(dir.path())?;
        let (worker, device) = enroll_worker(&mut home, "lost-laptop").await?;
        let _ = enroll_worker(&mut home, "backup-host").await?;
        home.assign(
            &worker,
            AttemptRef {
                task_id: TaskId("task-active".to_owned()),
                attempt_id: AttemptId("1".to_owned()),
            },
        )?;
        let _ = execution::import_login(
            &mut Journal(&mut home),
            "acct-lost",
            "openai",
            "lost-laptop",
            "user",
        )?;
        let profile = FleetProfile {
            unique_edits: 3,
            undelivered_reports: 2,
            schedules: 1,
            ..voter_profile(&["home", "lost-laptop"])
        };
        let waiting = retire_machine(
            &mut home,
            &worker,
            RetirementOptions::default(),
            &profile,
            false,
            100,
        )?;
        assert_eq!(waiting.state, RetirementState::Waiting);

        let receipt = emergency_revoke_machine(&mut home, &worker, "lost laptop", 200)?;
        assert!(receipt.immediate);
        assert_eq!(receipt.revoked_at_ms, 200);
        assert_eq!(
            emergency_revoke_machine(&mut home, &worker, "duplicate call", 300)?,
            receipt
        );
        assert_eq!(
            execution::capacity(&Journal(&mut home), "lost-laptop")?.preset,
            Preset::Paused
        );
        (worker, device)
    };

    let mut restarted = open_coordinator(dir.path())?;
    assert_eq!(
        emergency_revoke_receipt(&restarted, &worker)?.map(|r| r.revoked_at_ms),
        Some(200)
    );
    assert!(matches!(
        sync_worker(&mut restarted, "lost-laptop", &mut device, Timestamp(400)).await,
        Err(SessionError::Refused {
            reason: Refusal::Revoked,
            ..
        })
    ));
    assert!(matches!(
        execution::transfer_lease(&mut Journal(&mut restarted), "acct-lost", "backup-host", 1),
        Err(LeaseError::Revoked)
    ));
    assert!(matches!(
        execution::transfer_lease(&mut Journal(&mut restarted), "acct-lost", "lost-laptop", 2),
        Err(LeaseError::Revoked)
    ));
    assert_eq!(std::fs::read(&host_marker)?, b"untouched");

    let owner = PrivateKey::generate();
    let lost_device_key = PrivateKey::generate();
    let mut custody = Custody::new(Id::new(7)?, owner.public());
    custody.authorize(lost_device_key.public())?;
    revoke_cloud_device(&mut custody, lost_device_key.public())?;
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn refusals_and_abort_preserve_safety_guarantees() -> TestResult {
    let dir = TempDir::new()?;
    let mut home = open_coordinator(dir.path())?;
    let unknown = NodeKey("node-unknown".to_owned());

    assert!(matches!(
        retire_machine(
            &mut home,
            &unknown,
            RetirementOptions::default(),
            &FleetProfile::default(),
            false,
            10,
        ),
        Err(RetirementError::NotEnrolled)
    ));
    assert!(matches!(
        emergency_revoke_machine(&mut home, &unknown, "lost", 10),
        Err(RetirementError::NotEnrolled)
    ));

    let (worker, mut device) = enroll_worker(&mut home, "worker-d").await?;
    let bad_options = RetirementOptions {
        wait_timeout_secs: MAX_RETIRE_WAIT_SECS + 1,
        ..RetirementOptions::default()
    };
    assert!(matches!(
        retire_machine(&mut home, &worker, bad_options, &FleetProfile::default(), false, 20),
        Err(RetirementError::Refused(ref r)) if r.reason == "invalid_options"
    ));

    let attempt = AttemptRef {
        task_id: TaskId("task-busy".to_owned()),
        attempt_id: AttemptId("1".to_owned()),
    };
    home.assign(&worker, attempt.clone())?;
    sync_worker(&mut home, "worker-d", &mut device, Timestamp(25)).await?;

    let fail_if_busy = RetirementOptions {
        mode: RetirementMode::FailIfBusy,
        ..RetirementOptions::default()
    };
    let failed = retire_machine(
        &mut home,
        &worker,
        fail_if_busy,
        &FleetProfile::default(),
        false,
        30,
    )?;
    assert_eq!(failed.state, RetirementState::Failed);

    let aborted = abort_retirement(&mut home, &worker, 40)?;
    assert_eq!(aborted.state, RetirementState::Aborted);

    finish_attempt(&mut home, "worker-d", &mut device, &attempt).await?;
    let done = retire_machine(
        &mut home,
        &worker,
        fail_if_busy,
        &FleetProfile::default(),
        false,
        50,
    )?;
    assert_eq!(done.state, RetirementState::Done);
    assert!(matches!(
        abort_retirement(&mut home, &worker, 60),
        Err(RetirementError::Refused(ref r)) if r.reason == "already_done"
    ));
    Ok(())
}

#[tokio::test]
async fn retirement_resumes_after_lease_edit_schedule_and_witness_resolution() -> TestResult {
    use orbist_engine::work;
    use orbist_fleet::consensus::Node;

    let dir = TempDir::new()?;
    let mut home = open_coordinator(dir.path())?;
    let (worker, _) = enroll_worker(&mut home, "worker-b").await?;
    let _ = enroll_worker(&mut home, "worker-c").await?;
    let mut local = Coordinator::restore(
        peer_identity("worker-b"),
        ([100, 64, 0, 9], 4100).into(),
        Store::open(&dir.path().join("worker.redb"))?,
    )?;
    work::schedule(&mut local, "nightly", 100, 0)?;
    let topology = Topology {
        data_voters: vec!["home".into(), "worker-c".into()],
        witness: Some(worker.0.clone()),
    };
    let mut leader = Node::<u8>::new("home", topology.clone());
    let mut standby = Node::<u8>::new("worker-c", topology);
    let set_edits = |home: &mut Coordinator, local_files| {
        execution::set_context(
            &mut Journal(home),
            "task",
            "worker-b",
            Context {
                authorized: true,
                local_files,
            },
        )
    };
    set_edits(&mut home, true)?;
    let _ = execution::import_login(
        &mut Journal(&mut home),
        "portable",
        "anthropic",
        "worker-b",
        "user",
    )?;
    let retire = |home: &mut Coordinator, local: &Coordinator, leader: &Node<u8>, now| {
        retire_machine(
            home,
            &worker,
            RetirementOptions::default(),
            &FleetProfile {
                schedules: preview_retirement(local, &worker, &FleetProfile::default())?.schedules,
                topology: Some(leader.topology().clone()),
                ..FleetProfile::default()
            },
            false,
            now,
        )
    };
    let waiting = retire(&mut home, &local, &leader, 100)?;
    assert_eq!(waiting.state, RetirementState::Waiting);
    assert_eq!(waiting.preview.unique_edits, 1);
    assert_eq!(waiting.preview.account_leases, 1);
    assert_eq!(waiting.preview.schedules, 1);
    assert_eq!(waiting.preview.voter_roles, 1);
    assert_eq!(
        execution::capacity(&Journal(&mut home), "worker-b")?.preset,
        Preset::Paused
    );
    drop(home);
    let mut home = open_coordinator(dir.path())?;
    assert_eq!(retirement_status(&home, &worker)?.as_ref(), Some(&waiting));
    let moved = execution::transfer_lease(&mut Journal(&mut home), "portable", "worker-c", 1)?;
    assert_eq!(moved.holder, "worker-c");
    set_edits(&mut home, false)?;
    let remaining = retire(&mut home, &local, &leader, 200)?;
    assert_eq!(remaining.preview.account_leases, 0);
    assert_eq!(remaining.preview.unique_edits, 0);
    assert_eq!(remaining.preview.schedules, 1);
    assert_eq!(remaining.state, RetirementState::Waiting);
    work::pause_rule(&mut local, "nightly", true)?;
    leader
        .appoint_witness("replacement")
        .map_err(|_| "witness proposal")?;
    let uncommitted = retire(&mut home, &local, &leader, 300)?;
    assert_eq!(uncommitted.state, RetirementState::Waiting);
    assert_eq!(uncommitted.preview.schedules, 0);
    assert_eq!(uncommitted.preview.voter_roles, 1);
    assert!(!is_machine_forgotten(&home, &worker)?);
    let reply = standby.on_append(leader.append_for("worker-c").ok_or("missing proposal")?);
    leader
        .on_append_reply(&reply)
        .map_err(|_| "witness commit")?;
    let done = retire(&mut home, &local, &leader, 400)?;
    assert_eq!(done.state, RetirementState::Done);
    assert_eq!(done.blockers(), []);
    assert_eq!(
        done.stage(RetirementStage::Drain),
        waiting.stage(RetirementStage::Drain)
    );
    assert!(is_machine_forgotten(&home, &worker)?);
    Ok(())
}
