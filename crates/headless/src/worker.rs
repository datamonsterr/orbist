mod config;
mod runner;
#[cfg(all(test, unix))]
mod tests;
mod workspace;

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::Ordering,
        mpsc::{Receiver, Sender, channel},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use orbist_domain::{
    recovery::{MAX_AUTO_RECOVERIES, RecoveryState, may_auto_recover},
    tasks::AttemptRef,
};
use orbist_engine::execution::{self, DriveError, Harness, Programs, Turn};
use orbist_fleet::Device;
use orbist_protocol::{
    AttemptState, NodeKey, Refusal,
    workload::{Batch, Event, Order, Poll, Profile, Started, Transfer},
};
use orbist_remote::{
    control::{Delivery, RunControl, RunScope, Status},
    launch::{AdmitDecision, Outcome, TargetAnswer},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) use config::configure;
use config::{ensure_private_dir, read_json, write_json};
use runner::{ActiveRun, RunUpdate, scrub_text};
use workspace::{
    confirm_existing_workspace, prepare_worktree, validate_handoff_id, worktrees_root,
};

const STATE_FILE: &str = "worker-state.json";
const RESTARTED: &str = "worker restarted before run completed";
const RESUME_FAILED: &str = "worker restarted and could not resume the run";
const RESUME_WAIT_MS: u64 = 60_000;

type HandoffResolver = fn(&Path, &str, &Profile, &AttemptRef) -> io::Result<PathBuf>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Lifecycle {
    Pending,
    Running,
    Finished,
}

#[derive(Debug, Serialize, Deserialize)]
struct RunEntry {
    #[serde(default)]
    limits: Option<orbist_protocol::workload::RunLimits>,
    attempt: AttemptRef,
    origin: String,
    digest: [u8; 32],
    control: RunControl,
    started: Option<Started>,
    tokens: u64,
    workspace: Option<PathBuf>,
    handoff: bool,
    session: Option<String>,
    lifecycle: Lifecycle,
    #[serde(default)]
    profile: Option<Profile>,
    #[serde(default)]
    instructions: Vec<String>,
    #[serde(default)]
    recoveries: u8,
    #[serde(default)]
    generation: Option<u64>,
    #[serde(skip)]
    orphaned_at: Option<u64>,
    #[serde(skip)]
    prepared: Option<(PathBuf, Harness)>,
}

#[derive(Debug, Default, Deserialize)]
struct PersistedState {
    #[serde(default)]
    runs: Vec<RunEntry>,
}

#[derive(Serialize)]
struct PersistedStateRef<'a> {
    version: u32,
    runs: Vec<&'a RunEntry>,
}

pub(crate) struct Worker {
    directory: PathBuf,
    programs: Programs,
    pools: orbist_store::Store,
    node: NodeKey,
    runs: BTreeMap<AttemptRef, RunEntry>,
    active: BTreeMap<AttemptRef, ActiveRun>,
    updates_tx: Sender<RunUpdate>,
    updates_rx: Receiver<RunUpdate>,
    last_now_ms: u64,
    max_concurrent: u32,
    quiet_health: bool,
    handoff: HandoffResolver,
    transfer_reply: Option<Transfer>,
    launch_time: fn() -> io::Result<u64>,
}

impl Worker {
    #[cfg(target_os = "linux")]
    pub(crate) fn before_sleep(directory: &Path) -> io::Result<()> {
        orbist_trace::skip!("The worker suspend listener records capture completion");
        let Some(state) = read_json::<PersistedState>(&directory.join(STATE_FILE))? else {
            return Ok(());
        };
        let mut store = orbist_store::Store::open(&directory.join("checkpoints.redb"))
            .map_err(io::Error::other)?;
        let mut failure = None;
        for run in state
            .runs
            .into_iter()
            .filter(|run| run.lifecycle == Lifecycle::Running)
        {
            let Some(root) = run.workspace else { continue };
            let evidence = orbist_fleet::TurnEvidence {
                attempt: run.attempt.attempt_id,
                objective: run.attempt.task_id.0,
                acceptance: Vec::new(),
                completed: Vec::new(),
                tool_results: Vec::new(),
                provider_session: run.session,
                artifacts: Vec::new(),
            };
            if let Err(error) = orbist_fleet::capture(&root, evidence, &mut store, wall_ms()?) {
                failure = Some(io::Error::other(error));
            }
        }
        failure.map_or(Ok(()), Err)
    }

    pub(crate) fn open(directory: &Path, programs: &Programs, node: &NodeKey) -> io::Result<Self> {
        orbist_trace::skip!(
            "Worker::open is a storage helper and its caller records the resulting transition"
        );
        ensure_private_dir(directory)?;
        orbist_engine::execution::DeviceVault::new(directory)
            .protect_output()
            .map_err(io::Error::other)?;
        let state = read_json::<PersistedState>(&directory.join(STATE_FILE))?.unwrap_or_default();
        let runs = state
            .runs
            .into_iter()
            .map(|entry| (entry.attempt.clone(), entry))
            .collect();
        let (updates_tx, updates_rx) = channel();
        Ok(Self {
            directory: directory.to_path_buf(),
            programs: programs.clone(),
            pools: orbist_store::Store::open(&directory.join("worker-pools.redb"))
                .map_err(io::Error::other)?,
            node: node.clone(),
            runs,
            active: BTreeMap::new(),
            updates_tx,
            updates_rx,
            last_now_ms: 0,
            quiet_health: false,
            max_concurrent: orbist_protocol::control::DEFAULT_WORKER_SLOTS,
            handoff: crate::transfer::imported,
            transfer_reply: None,
            launch_time: wall_ms,
        })
    }

    #[cfg(all(test, unix))]
    fn with_handoff(mut self, resolver: HandoffResolver) -> Self {
        self.handoff = resolver;
        self
    }

    pub(crate) fn repository(&self, profile: &Profile) -> io::Result<PathBuf> {
        orbist_trace::skip!("Resolves the repository path and records nothing");
        config::authorize_profile(&self.directory, profile).map(|(repo, _)| repo)
    }

    pub(crate) fn workspace(&self, source: &AttemptRef) -> io::Result<PathBuf> {
        orbist_trace::skip!("Resolves the workspace path and records nothing");
        let entry = self
            .runs
            .get(source)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown attempt"))?;
        if entry.lifecycle != Lifecycle::Finished {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "attempt has not finished",
            ));
        }
        let path = entry.workspace.as_deref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "attempt has no confirmed local workspace",
            )
        })?;
        let canonical = confirm_existing_workspace(path)?;
        if !entry.handoff {
            let root = std::fs::canonicalize(worktrees_root(&self.directory))?;
            if !canonical.starts_with(&root) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "workspace is outside worker storage",
                ));
            }
        }
        Ok(canonical)
    }

    fn pool_available(&self, profile: &Profile) -> io::Result<bool> {
        orbist_trace::skip!("Reads pool capacity and records nothing");
        let pool = if profile.driver == "agy" {
            "antigravity"
        } else {
            &profile.driver
        };
        execution::available(
            &self.pools,
            &profile.account,
            pool,
            self.current_ms() / 1000,
        )
        .map_err(io::Error::other)
    }

    pub(crate) fn trace_health(&self, free_mib: u64) {
        if !self.quiet_health {
            orbist_trace::event!("worker.health", "free_mib": free_mib);
        }
    }

    pub(crate) fn load_device_cap(&mut self, data: &Path) -> io::Result<()> {
        orbist_trace::skip!("Worker advertises only the verified slot cap");
        let settings =
            orbist_engine::desktop::applied_device_settings(data).map_err(io::Error::other)?;
        self.quiet_health = settings
            .iter()
            .any(|row| row.name == "device.Diagnostics" && row.value == "Quiet");
        self.max_concurrent = match settings
            .iter()
            .find(|row| row.name == "device.Cap")
            .map(|row| row.value.as_str())
        {
            Some("One") => 1,
            Some("Two") => 2,
            None => orbist_protocol::control::DEFAULT_WORKER_SLOTS,
            Some(_) => return Err(io::Error::other("Invalid worker slot cap")),
        };
        Ok(())
    }

    pub(crate) fn poll(&mut self, device: &mut Device, now_ms: u64) -> io::Result<Poll> {
        orbist_trace::skip!(
            "Frequent worker loop poll; real transitions are traced in the handlers it calls"
        );
        self.last_now_ms = now_ms;
        let mut dirty = self.reconcile_orphans(device)?;
        dirty |= self.drain_updates(device)?;
        dirty |= self.check_withdrawals(device);
        if dirty {
            self.save()?;
        }
        let mut profiles = Vec::new();
        for profile in config::active_profiles(&self.directory, &self.programs)? {
            if self.pool_available(&profile)? {
                profiles.push(profile);
            }
        }
        let busy = self
            .runs
            .values()
            .filter(|entry| entry.lifecycle != Lifecycle::Finished)
            .count();
        let active_count = u32::try_from(busy).unwrap_or(u32::MAX);
        let capacity = self.max_concurrent.saturating_sub(active_count);
        let event = self.next_due_event(now_ms);
        Ok(Poll {
            generation: device.authenticated_generation().unwrap_or(0),
            profiles,
            observed_ms: now_ms,
            capacity,
            event,
            transfer: self.transfer_reply.clone(),
        })
    }

    pub(crate) fn receive(&mut self, device: &mut Device, batch: Batch) -> io::Result<()> {
        orbist_trace::skip!(
            "Receives orders over the coordinator link, and handle_order traces each order"
        );
        if device.authenticated_generation() != Some(batch.generation) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                Refusal::Revoked,
            ));
        }
        let mut dirty = self.drain_updates(device)?;
        if let Some(receipt) = batch.receipt
            && let Some(entry) = self.runs.get_mut(&receipt.attempt)
            && let Some(sent) = entry
                .control
                .pending()
                .first()
                .filter(|report| report.sequence == receipt.sequence)
                .cloned()
        {
            dirty |= entry
                .control
                .settle(&sent, Delivery::Received, self.last_now_ms);
        }
        for attempt in &batch.stops {
            if let Some(entry) = self
                .runs
                .get(attempt)
                .filter(|r| r.lifecycle == Lifecycle::Pending)
            {
                self.fail_before_start(
                    device,
                    attempt,
                    entry.digest,
                    "stopped before launch",
                    false,
                )?;
                dirty = true;
            } else {
                dirty |= self.request_stop_for(attempt);
            }
        }
        if let Some(order) = batch.order {
            let stopped = batch.stops.contains(&order.attempt);
            self.handle_order(device, order, stopped)?;
            dirty = true;
        }
        if dirty {
            self.save()?;
        }
        match (&self.transfer_reply, batch.transfer.as_ref()) {
            (Some(reply), Some(Transfer::Confirmed { id }))
                if orbist_fleet::transfer::reply_id(reply) == Some(id.as_str()) =>
            {
                self.transfer_reply = None;
            }
            (None, Some(request)) => {
                self.transfer_reply = crate::transfer::handle(
                    &self.directory,
                    request,
                    |attempt| self.workspace(attempt),
                    |profile| self.repository(profile),
                );
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn awaiting_launch(&self) -> bool {
        orbist_trace::skip!("Reads whether any run awaits launch");
        self.runs.values().any(|entry| entry.prepared.is_some())
    }

    fn handle_order(
        &mut self,
        device: &mut Device,
        order: Order,
        stopped_in_batch: bool,
    ) -> io::Result<()> {
        orbist_trace::event!("worker.order_received");
        if order.worker != self.node {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "order targets a different worker",
            ));
        }
        let digest = order_digest(&order)?;
        let decision = device
            .admit_order(&order.attempt, &order.worker, digest)
            .map_err(|error| io::Error::new(io::ErrorKind::PermissionDenied, error))?;
        match decision {
            AdmitDecision::Admitted => {
                self.prepare_admitted(device, &order, digest, stopped_in_batch)
            }
            AdmitDecision::Answer(TargetAnswer::Pending) => {
                let Some(entry) = self.runs.get_mut(&order.attempt) else {
                    return Ok(());
                };
                let Some((repository, harness)) = entry.prepared.take() else {
                    return Ok(());
                };
                let workspace = entry
                    .workspace
                    .clone()
                    .ok_or_else(|| io::Error::other("missing prepared workspace"))?;
                let key = serde_json::to_string(&order.attempt)?;
                let scope = format!("{digest:x?}");
                if let Err(error) = orbist_fleet::reserve_launch(
                    &mut self.pools,
                    &key,
                    &scope,
                    (self.launch_time)()?,
                ) {
                    return self.fail_before_start(
                        device,
                        &order.attempt,
                        digest,
                        &launch_error(error).to_string(),
                        false,
                    );
                }
                self.start_process(device, order, digest, harness, &workspace, &repository)
            }
            AdmitDecision::Answer(TargetAnswer::Settled(Outcome::NotStarted {
                reason,
                refused,
            })) => {
                if !self.runs.contains_key(&order.attempt) {
                    let mut control = RunControl::new(scope_for(&order, &self.node));
                    drop(control.record(
                        Status::PreparationFailed {
                            can_retry: refused.is_some(),
                        },
                        reason,
                    ));
                    self.runs.insert(
                        order.attempt.clone(),
                        RunEntry {
                            attempt: order.attempt,
                            origin: order.origin,
                            digest,
                            control,
                            started: None,
                            tokens: 0,
                            workspace: None,
                            limits: None,
                            handoff: false,
                            session: None,
                            lifecycle: Lifecycle::Finished,
                            profile: None,
                            instructions: Vec::new(),
                            recoveries: 0,
                            generation: None,
                            orphaned_at: None,
                            prepared: None,
                        },
                    );
                }
                Ok(())
            }
            AdmitDecision::Answer(_) => Ok(()),
        }
    }

    fn prepare_admitted(
        &mut self,
        device: &mut Device,
        order: &Order,
        digest: [u8; 32],
        stopped_in_batch: bool,
    ) -> io::Result<()> {
        orbist_trace::skip!(
            "Prepares an admitted order; launch and refusal are traced in start_process and fail_before_start"
        );
        self.runs.insert(
            order.attempt.clone(),
            RunEntry {
                attempt: order.attempt.clone(),
                origin: order.origin.clone(),
                digest,
                control: RunControl::new(scope_for(order, &self.node)),
                started: None,
                tokens: 0,
                workspace: None,
                limits: order.limits.clone(),
                handoff: order.handoff.is_some(),
                session: None,
                lifecycle: Lifecycle::Pending,
                profile: Some(order.profile.clone()),
                instructions: order.instructions.clone(),
                recoveries: 0,
                generation: device.authenticated_generation(),
                orphaned_at: None,
                prepared: None,
            },
        );
        self.save()?;

        if stopped_in_batch || device.withdrawal_requested(&order.attempt) {
            return self.fail_before_start(
                device,
                &order.attempt,
                digest,
                "stopped before launch",
                false,
            );
        }

        let (repository, harness) = match config::authorize_profile(&self.directory, &order.profile)
        {
            Ok(authorized) => authorized,
            Err(error) => {
                return self.fail_before_start(
                    device,
                    &order.attempt,
                    digest,
                    &error.to_string(),
                    false,
                );
            }
        };
        if !config::driver_available(&self.programs, harness) {
            return self.fail_before_start(
                device,
                &order.attempt,
                digest,
                "driver is not installed on this worker",
                false,
            );
        }

        if !self.pool_available(&order.profile)? {
            return self.fail_before_start(
                device,
                &order.attempt,
                digest,
                "account pool exhausted",
                true,
            );
        }
        let workspace = match self.prepare_workspace(&repository, order) {
            Ok(path) => path,
            Err(error) => {
                return self.fail_before_start(
                    device,
                    &order.attempt,
                    digest,
                    &error.to_string(),
                    false,
                );
            }
        };
        if let Some(entry) = self.runs.get_mut(&order.attempt) {
            entry.workspace = Some(workspace);
            entry.prepared = Some((repository, harness));
        }
        Ok(())
    }

    fn start_process(
        &mut self,
        device: &mut Device,
        order: Order,
        digest: [u8; 32],
        harness: Harness,
        workspace: &Path,
        repository: &Path,
    ) -> io::Result<()> {
        orbist_trace::event!("worker.attempt_launching");
        let key = serde_json::to_string(&order.attempt)?;
        let (pid, mut active_run) =
            match self.launch(device, &order, (harness, repository), &key, None) {
                Ok(spawned) => spawned,
                Err(error) => {
                    return self.fail_before_start(
                        device,
                        &order.attempt,
                        digest,
                        &error.to_string(),
                        false,
                    );
                }
            };

        let thread_id = format!("pid-{pid}");
        let run_id = if order.attempt.attempt_id.0.is_empty() {
            format!("run-{pid}")
        } else {
            order.attempt.attempt_id.0.clone()
        };
        let marked = device
            .mark_started(&order.attempt, digest, thread_id, run_id)
            .map_err(io::Error::other)?;
        if !marked {
            active_run.stop.store(true, Ordering::SeqCst);
            if let Some(handle) = active_run.handle.take() {
                drop(handle.join());
            }
            return self.fail_before_start(
                device,
                &order.attempt,
                digest,
                "failed to record started state",
                false,
            );
        }

        let started = Started {
            machine: self.node.0.clone(),
            driver: order.profile.driver.clone(),
            version: execution::probe_harness_version(&self.programs, harness),
            model: None,
            options: Vec::new(),
            masked_account: config::mask_account(&order.profile.account),
            permission: config::permission_summary(&order.profile.grants),
            revision: order.profile.revision,
            workspace: workspace.display().to_string(),
            at_ms: self.current_ms(),
            pid,
        };
        if let Some(entry) = self.runs.get_mut(&order.attempt) {
            entry.started = Some(started);
            entry.lifecycle = Lifecycle::Running;
            drop(entry.control.record(
                Status::Started,
                format!("started {} (pid {pid})", order.profile.driver),
            ));
        }
        self.active.insert(order.attempt, active_run);
        Ok(())
    }

    fn launch(
        &self,
        device: &Device,
        order: &Order,
        (harness, repository): (Harness, &Path),
        key: &str,
        resume: Option<&str>,
    ) -> io::Result<(u32, ActiveRun)> {
        orbist_trace::skip!(
            "Spawns under the launch approval; start_process and resume_orphan record the launch"
        );
        let entry = self
            .runs
            .get(&order.attempt)
            .ok_or_else(|| io::Error::other("unknown attempt"))?;
        let digest = entry.digest;
        let workspace = entry
            .workspace
            .as_deref()
            .ok_or_else(|| io::Error::other("missing prepared workspace"))?;
        runner::spawn_native(
            &self.directory,
            &self.programs,
            harness,
            order,
            (workspace, resume),
            self.updates_tx.clone(),
            || {
                if device.authenticated_generation().is_none()
                    || device.withdrawal_requested(&order.attempt)
                    || !config::authorize_profile(&self.directory, &order.profile)
                        .is_ok_and(|(current, _)| current == repository)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        Refusal::Revoked,
                    ));
                }
                let change = orbist_fleet::spending(
                    &self.pools,
                    key,
                    &format!("{digest:x?}"),
                    (self.launch_time)()?,
                )
                .map_err(launch_error)?;
                self.pools.apply(&[change]).map_err(io::Error::other)
            },
        )
    }

    fn awaiting_authority(&mut self, attempt: &AttemptRef) -> bool {
        orbist_trace::skip!("Pure wait bookkeeping; reconcile_orphans records the outcome");
        let now = self.last_now_ms;
        self.runs.get_mut(attempt).is_some_and(|entry| {
            now.saturating_sub(*entry.orphaned_at.get_or_insert(now)) < RESUME_WAIT_MS
        })
    }

    fn resume_orphan(
        &mut self,
        device: &Device,
        attempt: &AttemptRef,
        digest: [u8; 32],
    ) -> io::Result<Option<&'static str>> {
        let Some(entry) = self.runs.get_mut(attempt) else {
            return Ok(Some(RESTARTED));
        };
        let current = entry.generation.is_some()
            && device.authenticated_generation() == entry.generation
            && matches!(device.attempt(attempt), Some(AttemptState::Running))
            && !device.withdrawal_requested(attempt);
        let (true, Some(profile), Some(session), Some(_)) = (
            current,
            entry.profile.clone(),
            entry.session.clone(),
            entry.workspace.as_ref(),
        ) else {
            return Ok(Some(RESTARTED));
        };
        if !may_auto_recover(RecoveryState::Interrupted, entry.recoveries) {
            return Ok(Some(RESTARTED));
        }
        let order = Order {
            attempt: attempt.clone(),
            origin: entry.origin.clone(),
            worker: self.node.clone(),
            profile,
            prompt: String::new(),
            limits: entry.limits.clone(),
            instructions: entry.instructions.clone(),
            handoff: None,
        };
        entry.recoveries += 1;
        let recovery = entry.recoveries;
        orbist_trace::event!("worker.attempt_resuming", "task": &attempt.task_id.0, "recovery": recovery);
        self.save()?;
        let Ok((repository, harness)) = config::authorize_profile(&self.directory, &order.profile)
        else {
            return Ok(Some(RESUME_FAILED));
        };
        let key = format!("{}#recovery-{recovery}", serde_json::to_string(attempt)?);
        let scope = format!("{digest:x?}");
        if orbist_fleet::reserve_launch(&mut self.pools, &key, &scope, (self.launch_time)()?)
            .is_err()
        {
            return Ok(Some(RESUME_FAILED));
        }
        let Ok((pid, active_run)) =
            self.launch(device, &order, (harness, &repository), &key, Some(&session))
        else {
            return Ok(Some(RESUME_FAILED));
        };
        if let Some(entry) = self.runs.get_mut(attempt) {
            drop(entry.control.record(
                Status::Progress,
                format!(
                    "resumed after worker restart ({recovery} of {MAX_AUTO_RECOVERIES}, pid {pid})"
                ),
            ));
        }
        self.active.insert(attempt.clone(), active_run);
        Ok(None)
    }

    fn prepare_workspace(&self, repository: &Path, order: &Order) -> io::Result<PathBuf> {
        orbist_trace::skip!(
            "Prepares the workspace on disk; failure surfaces through fail_before_start"
        );
        if let Some(handoff_id) = order.handoff.as_deref() {
            validate_handoff_id(handoff_id)?;
            let imported =
                (self.handoff)(&self.directory, handoff_id, &order.profile, &order.attempt)?;
            confirm_existing_workspace(&imported)
        } else {
            prepare_worktree(&self.directory, repository, &order.attempt)
        }
    }

    fn finish_order(
        &self,
        device: &mut Device,
        attempt: &AttemptRef,
        digest: [u8; 32],
        state: AttemptState,
    ) -> io::Result<()> {
        orbist_trace::event!("worker.order_finished");
        device
            .finish_order(attempt, digest, state)
            .map_err(io::Error::other)?;
        let key = serde_json::to_string(attempt)?;
        let changes: Vec<_> = std::iter::once(key.clone())
            .chain((1..=MAX_AUTO_RECOVERIES).map(|n| format!("{key}#recovery-{n}")))
            .map(|key| orbist_store::Change::Delete {
                scope: orbist_store::Scope::Approvals,
                key,
            })
            .collect();
        self.pools.apply(&changes).map_err(io::Error::other)
    }

    fn fail_before_start(
        &mut self,
        device: &mut Device,
        attempt: &AttemptRef,
        digest: [u8; 32],
        reason: &str,
        can_retry: bool,
    ) -> io::Result<()> {
        orbist_trace::event!("worker.attempt_refused", "task": &attempt.task_id.0, "can_retry": can_retry);
        let scrubbed = scrub_text(reason);
        self.finish_order(
            device,
            attempt,
            digest,
            AttemptState::Failed {
                reason: scrubbed.clone(),
            },
        )?;
        if let Some(entry) = self.runs.get_mut(attempt) {
            entry.lifecycle = Lifecycle::Finished;
            entry.prepared = None;
            drop(
                entry
                    .control
                    .record(Status::PreparationFailed { can_retry }, scrubbed),
            );
        }
        Ok(())
    }

    fn reconcile_orphans(&mut self, device: &mut Device) -> io::Result<bool> {
        orbist_trace::event!("worker.orphans_reconciled");
        let orphans: Vec<(AttemptRef, Lifecycle, [u8; 32])> = self
            .runs
            .iter()
            .filter(|(attempt, entry)| {
                entry.lifecycle != Lifecycle::Finished
                    && entry.prepared.is_none()
                    && !self.active.contains_key(*attempt)
            })
            .map(|(attempt, entry)| (attempt.clone(), entry.lifecycle, entry.digest))
            .collect();
        if orphans.is_empty() {
            return Ok(false);
        }
        for (attempt, lifecycle, digest) in orphans {
            let stop_requested = device.withdrawal_requested(&attempt)
                || self
                    .runs
                    .get(&attempt)
                    .is_some_and(|entry| entry.control.queue_held());
            match lifecycle {
                Lifecycle::Pending => {
                    self.fail_before_start(
                        device,
                        &attempt,
                        digest,
                        "worker restarted before launch",
                        true,
                    )?;
                }
                Lifecycle::Running => {
                    let failure = if stop_requested {
                        Some("stopped before worker restart")
                    } else {
                        match device.authenticated_generation() {
                            None if self.awaiting_authority(&attempt) => None,
                            None => Some(RESTARTED),
                            Some(_) => self.resume_orphan(device, &attempt, digest)?,
                        }
                    };
                    let Some(reason) = failure else {
                        continue;
                    };
                    let status = if stop_requested {
                        Status::Cancelled
                    } else {
                        Status::Failed
                    };
                    let attempt_state = AttemptState::Failed {
                        reason: reason.to_owned(),
                    };
                    self.finish_order(device, &attempt, digest, attempt_state)?;
                    if let Some(entry) = self.runs.get_mut(&attempt) {
                        entry.lifecycle = Lifecycle::Finished;
                        drop(entry.control.record(status, reason.to_owned()));
                    }
                }
                Lifecycle::Finished => {}
            }
        }
        Ok(true)
    }

    fn drain_updates(&mut self, device: &mut Device) -> io::Result<bool> {
        orbist_trace::skip!("Per-poll update drain on the worker loop");
        let mut dirty = false;
        while let Ok(update) = self.updates_rx.try_recv() {
            dirty = true;
            match update {
                RunUpdate::Session { attempt, session } => {
                    if let Some(entry) = self.runs.get_mut(&attempt) {
                        entry.session = Some(session);
                    }
                }
                RunUpdate::Finished {
                    attempt,
                    cancelled,
                    outcome,
                } => self.settle_finished(device, &attempt, cancelled, outcome)?,
            }
        }
        Ok(dirty)
    }

    fn settle_finished(
        &mut self,
        device: &mut Device,
        attempt: &AttemptRef,
        cancelled: bool,
        outcome: Result<Turn, DriveError>,
    ) -> io::Result<()> {
        orbist_trace::event!("worker.attempt_settled", "cancelled": cancelled);
        if let Some(mut active) = self.active.remove(attempt)
            && let Some(handle) = active.handle.take()
        {
            drop(handle.join());
        }
        let Some((digest, stop_held)) = self
            .runs
            .get(attempt)
            .filter(|entry| entry.lifecycle == Lifecycle::Running)
            .map(|entry| (entry.digest, entry.control.queue_held()))
        else {
            return Ok(());
        };
        let stopped = cancelled || stop_held || device.withdrawal_requested(attempt);
        if !stopped
            && let Err(DriveError::CutOff(signal)) = &outcome
            && let Some(started) = self
                .runs
                .get(attempt)
                .and_then(|entry| entry.started.as_ref())
        {
            let account = config::expected_account(&started.driver);
            let task = serde_json::to_string(attempt)?;
            let now = self.current_ms() / 1000;
            execution::bind_pool(
                &mut self.pools,
                &task,
                &account,
                &signal.pool,
                &format!("Pinned:{account}"),
            )
            .map_err(io::Error::other)?;
            execution::record_cut_off(&mut self.pools, &task, now, Some(signal), |_| Ok(None))
                .map_err(io::Error::other)?;
        }
        let (attempt_state, status, summary, tokens) = classify_outcome(stopped, outcome);
        self.finish_order(device, attempt, digest, attempt_state)?;
        if let Some(entry) = self.runs.get_mut(attempt) {
            entry.tokens = tokens;
            entry.lifecycle = Lifecycle::Finished;
            drop(entry.control.record(status, summary));
        }
        Ok(())
    }

    fn check_withdrawals(&mut self, device: &Device) -> bool {
        orbist_trace::skip!(
            "Worker::check_withdrawals is a pure decision or conversion and the caller records the outcome"
        );
        let withdrawn: Vec<AttemptRef> = self
            .runs
            .iter()
            .filter(|(attempt, entry)| {
                entry.lifecycle != Lifecycle::Finished && device.withdrawal_requested(attempt)
            })
            .map(|(attempt, _)| attempt.clone())
            .collect();
        let mut dirty = false;
        for attempt in withdrawn {
            dirty |= self.request_stop_for(&attempt);
        }
        dirty
    }

    fn request_stop_for(&mut self, attempt: &AttemptRef) -> bool {
        orbist_trace::event!("worker.stop_requested", "task": &attempt.task_id.0);
        let Some(entry) = self.runs.get_mut(attempt) else {
            return false;
        };
        if entry.control.queue_held() {
            return false;
        }
        let scope = RunScope {
            origin: entry.origin.clone(),
            task: attempt.task_id.0.clone(),
            run: attempt.attempt_id.0.clone(),
            worker: self.node.0.clone(),
        };
        let requested = entry.control.request_stop(&scope);
        if let Some(active) = self.active.get(attempt) {
            active.stop.store(true, Ordering::SeqCst);
        }
        requested
    }

    fn next_due_event(&self, now_ms: u64) -> Option<Event> {
        orbist_trace::skip!("Computes the next due timer from run state");
        for entry in self.runs.values() {
            if let Ok(Some(report)) = entry.control.due(now_ms) {
                let started = (report.status == Status::Started)
                    .then(|| entry.started.clone())
                    .flatten();
                let tokens = if report.status == Status::Completed {
                    entry.tokens
                } else {
                    0
                };
                return Some(Event {
                    report: report.clone(),
                    started,
                    tokens,
                });
            }
        }
        None
    }

    fn current_ms(&self) -> u64 {
        orbist_trace::skip!(
            "Worker::current_ms is a pure read over its arguments and records nothing"
        );
        if self.last_now_ms > 0 {
            return self.last_now_ms;
        }
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|duration| u64::try_from(duration.as_millis()).ok())
            .unwrap_or(0)
    }

    fn save(&self) -> io::Result<()> {
        orbist_trace::skip!(
            "Worker::save is a storage helper and its caller records the resulting transition"
        );
        let persisted = PersistedStateRef {
            version: 1,
            runs: self.runs.values().collect(),
        };
        write_json(
            &self.directory,
            &self.directory.join(STATE_FILE),
            &persisted,
        )
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        orbist_trace::skip!("Drop only releases local handles after the run is already traced");
        for active in self.active.values() {
            active.stop.store(true, Ordering::SeqCst);
        }
        for (_, mut active) in std::mem::take(&mut self.active) {
            if let Some(handle) = active.handle.take() {
                drop(handle.join());
            }
        }
    }
}

fn classify_outcome(
    stopped: bool,
    outcome: Result<Turn, DriveError>,
) -> (AttemptState, Status, String, u64) {
    orbist_trace::skip!(
        "classify_outcome is a pure decision or conversion and the caller records the outcome"
    );
    if stopped {
        return (
            AttemptState::Failed {
                reason: "stopped by request".to_owned(),
            },
            Status::Cancelled,
            "stopped by request".to_owned(),
            0,
        );
    }
    match outcome {
        Ok(turn) => {
            let reply = scrub_text(&turn.reply);
            (
                AttemptState::Completed {
                    output: reply.clone(),
                },
                Status::Completed,
                reply,
                turn.tokens,
            )
        }
        Err(error @ (DriveError::CutOff(_) | DriveError::Suspended)) => {
            let reason = scrub_text(&error.to_string());
            (
                AttemptState::Failed {
                    reason: reason.clone(),
                },
                Status::Blocked,
                reason,
                0,
            )
        }
        Err(error) => {
            let reason = scrub_text(&error.to_string());
            (
                AttemptState::Failed {
                    reason: reason.clone(),
                },
                Status::Failed,
                reason,
                0,
            )
        }
    }
}

fn scope_for(order: &Order, node: &NodeKey) -> RunScope {
    orbist_trace::skip!(
        "scope_for is a pure decision or conversion and the caller records the outcome"
    );
    RunScope {
        origin: order.origin.clone(),
        task: order.attempt.task_id.0.clone(),
        run: order.attempt.attempt_id.0.clone(),
        worker: node.0.clone(),
    }
}

fn wall_ms() -> io::Result<u64> {
    orbist_trace::skip!("wall_ms is a pure read over its arguments and records nothing");
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    u64::try_from(elapsed.as_millis()).map_err(io::Error::other)
}

fn launch_error(error: orbist_fleet::OrderError) -> io::Error {
    orbist_trace::skip!(
        "launch_error is a pure decision or conversion and the caller records the outcome"
    );
    if matches!(error, orbist_fleet::OrderError::Durability(_)) {
        return io::Error::other(error);
    }
    io::Error::new(io::ErrorKind::PermissionDenied, Refusal::Revoked)
}

fn order_digest(order: &Order) -> io::Result<[u8; 32]> {
    orbist_trace::skip!("order_digest is a pure read over its arguments and records nothing");
    let encoded = serde_json::to_vec(order)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(Sha256::digest(&encoded).into())
}
