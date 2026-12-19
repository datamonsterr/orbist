use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use orbist_domain::{projects::NavigationTarget, recovery::RecoveryState, tasks::TaskId};
use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::control::{SettingKey, SettingValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    Journal, Turn as Observed, accounts, checkpoints, projects, record_turn, records::commit,
};
use crate::{
    execution::{
        self, AgentError, Client, DriveError, Harness, NativeLaunch, Opening, Process, Programs,
        Scrubber, SwitchError, ToolServer, Turn, converse, native_launch,
    },
    journal, work,
};

pub(super) const RUNS: &str = "desktop/run/";
use execution::limits::{self, Observation};
const CONTINUE: &str =
    "Continue the task where you stopped. Do not repeat work that is already done.";
const NATIVE: [(Harness, &str); 4] = [
    (Harness::Pi, "pi"),
    (Harness::Claude, "claude"),
    (Harness::Codex, "codex"),
    (Harness::Antigravity, "antigravity"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunState {
    Waiting,
    WaitingOnUser,
    Working,
    Done,
    #[serde(other)]
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub task: String,
    pub state: RunState,
    pub detail: String,
    pub account: String,
    pub provider: String,
    pub directory: PathBuf,
    pub started: u64,
    pub ended: u64,
}

impl Run {
    pub(super) fn waiting(task: &str) -> Self {
        Self {
            task: task.to_owned(),
            state: RunState::Waiting,
            detail: String::new(),
            account: String::new(),
            provider: String::new(),
            directory: PathBuf::new(),
            started: 0,
            ended: 0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Setup<'a> {
    pub data: &'a Path,
    pub programs: &'a Programs,
}

impl Setup<'_> {
    fn logins(&self) -> PathBuf {
        self.data.join("logins")
    }

    fn native(&self, run: &Run, harness: Harness) -> Option<NativeLaunch> {
        orbist_trace::skip!("run.started records the harness without exposing login paths");
        if run.account == format!("system-{}", run.provider) {
            NativeLaunch::system(harness)
        } else {
            native_launch(harness, &self.logins().join(&run.account))
        }
    }

    fn prepared_native(
        &self,
        home: &Coordinator,
        task: &work::Task,
        run: &Run,
        harness: Harness,
        installed: bool,
    ) -> Result<NativeLaunch, String> {
        use execution::Vault;
        orbist_trace::skip!("Preparation is recorded with the launch; account paths are private");
        let settings = home
            .device_settings(&home.identity().node_key)
            .map_err(|e| e.to_string())?
            .installed;
        let disabled = settings.get(&SettingKey::Mcp) == Some(&SettingValue::Disabled);
        let ask_before_tools = settings.get(&SettingKey::Permission) == Some(&SettingValue::Ask)
            || match task.target {
                NavigationTarget::Project(id) => projects::all_projects(home)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .any(|project| project.id == id && project.settings.ask_before_tools),
                NavigationTarget::Global => false,
            };
        if harness == Harness::Pi && ask_before_tools {
            return Err("Pi cannot ask before tools".into());
        }
        if harness == Harness::Pi && installed {
            let provider = super::secrets(home)
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|entry| {
                    entry.protected
                        && entry.name == run.account
                        && execution::pi_reference(&entry.use_note) == run.account
                })
                .ok_or("Review the Pi destination on this host")?
                .use_note;
            let key = execution::TaskVault::new(self.data, "Pi launch")
                .load(&run.account)
                .map_err(|_| "Unlock the host vault")?
                .ok_or("Enter the provider key on this host")?;
            let root = self.logins().join(&run.account);
            let model = journal::get::<execution::PoolAccount>(
                home,
                &format!("pool-account/{}", run.account),
            )
            .map_err(|e| e.to_string())?
            .and_then(|mut pool| pool.metrics.remove("model"))
            .unwrap_or_else(|| "default".to_owned());
            execution::prepare_pi_home(&provider, &model, &root)
                .map_err(|_| "Cannot prepare the Pi login")?;
            return Ok(execution::pi_launch(&provider, &root, Some(key)));
        }
        let launch = installed
            .then(|| self.native(run, harness))
            .flatten()
            .map(|launch| launch.ask_before_tools(harness, ask_before_tools))
            .ok_or_else(|| format!("{} is not installed on this computer", run.provider))?;
        if run.account != format!("system-{}", run.provider) {
            let target = crate::setup::home::Target {
                platform: std::env::consts::OS.into(),
                profile: if harness == Harness::Pi {
                    "pi".into()
                } else if run.provider == "antigravity" {
                    "agy".into()
                } else {
                    run.provider.clone()
                },
                device: home.identity().device_name.clone(),
                account: run.account.clone(),
                project: match task.target {
                    NavigationTarget::Project(id) => id.0.to_string(),
                    NavigationTarget::Global => String::new(),
                },
            };
            crate::setup::inherited::prepare(self.data, &target, &target.profile)?;
        }
        launch.restrict_mcp(harness, disabled)
    }

    fn installed(&self) -> Vec<Harness> {
        execution::discover(self.programs)
            .into_iter()
            .map(|installed| installed.harness)
            .collect()
    }
}

pub struct Order {
    limits: limits::Limits,
    pub task: String,
    harness: Harness,
    launch: NativeLaunch,
    programs: Programs,
    directory: PathBuf,
    instructions: Option<String>,
    system1: orbist_system1::Config,
    pub delivery: Option<Box<(execution::Operation, execution::System1Receipt)>>,
    resume: Option<String>,
    prompt: String,
    servers: Vec<Value>,
    stop: Arc<AtomicBool>,
}

impl Order {
    #[must_use]
    pub fn stop_switch(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    #[must_use]
    pub fn launch(&self) -> &NativeLaunch {
        &self.launch
    }

    #[must_use]
    pub fn servers(&self) -> &[Value] {
        &self.servers
    }

    pub fn serve_actions(&mut self, server: &ToolServer) {
        let effective = if self.system1.prune {
            server.proxied(&server.program)
        } else {
            server.clone()
        };
        self.launch.serve(self.harness, &effective);
        if self.harness == Harness::Claude && self.system1.compress {
            if let Some(pair) = server
                .arguments
                .windows(2)
                .find(|args| args[0] == "--state")
            {
                self.launch
                    .environment
                    .push(("ORBIST_DATA_DIR", pair[1].clone()));
            }
            self.launch
                .environment
                .push(("ORBIST_SYSTEM1_TASK", self.task.clone()));
            self.launch
                .with_system1_hooks(self.harness, &server.program, &self.system1, true);
        }
        if self.harness == Harness::Antigravity {
            self.servers = vec![effective.acp()];
        }
    }
}

pub(super) fn now() -> u64 {
    orbist_trace::skip!("Reads wall time for quota and run projections");
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

pub(super) fn save(home: &mut Coordinator, run: &Run) -> Result<(), ReplicaError> {
    let change = journal::put(format!("{RUNS}{}", run.task), run)?;
    commit(home, &[change])
}

pub fn runs(home: &Coordinator) -> Result<Vec<Run>, ReplicaError> {
    orbist_trace::skip!("Read-only run listing with live projections");
    let mut all = journal::list(home, RUNS)?;
    super::fleet::project_runs(home, &mut all);
    Ok(all)
}

pub(super) fn run_of(home: &Coordinator, task: &str) -> Result<Option<Run>, ReplicaError> {
    journal::get(home, &format!("{RUNS}{task}"))
}

pub(crate) fn working(journal: &impl Durable, task: &str) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only check whether a run is working");
    Ok(journal::read::<Run>(journal, &format!("{RUNS}{task}"))?
        .is_some_and(|run| run.state == RunState::Working))
}

pub fn queue_run(home: &mut Coordinator, task: &str) -> Result<(), ReplicaError> {
    orbist_trace::event!("run.queued", "task": task);
    if !execution::pending_effects(&Journal(home), task)?.is_empty() {
        return Err(ReplicaError::Unreplicated);
    }
    let mut journal = Journal(home);
    let attempt = execution::tracked_attempt(&journal, task)?
        .map(|known| execution::reset_attempt(&journal, task, known.point))
        .transpose()?;
    requeue(&mut journal, task, None, attempt)
}

fn requeue(
    journal: &mut impl Durable,
    task: &str,
    source: Option<checkpoints::Restart>,
    attempt: Option<orbist_store::Change>,
) -> Result<(), ReplicaError> {
    let restart_pending = source.is_some();
    let mut changes = queue_changes(task, source)?;
    changes.extend(attempt);
    journal.record(&changes)?;
    orbist_trace::event!("run.queued", "task": task, "restart": restart_pending);
    Ok(())
}

pub fn dispatch_recovery(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    let start = execution::service_starts(journal)?.len() - 1;
    if let Some(known) =
        execution::tracked_attempt(journal, task)?.filter(|known| known.interrupted_in(start))
        && !execution::assignment(journal, task)?.is_some_and(|held| held.held)
        && let Ok(attempt) = execution::recovery_change(journal, task, RecoveryState::Interrupted)?
    {
        requeue(journal, task, None, Some(attempt))?;
        orbist_trace::event!("recovery.dispatched", "task": task, "start": start, "has_point": known.point.is_some());
    }
    Ok(())
}

pub(super) fn queue_changes(
    task: &str,
    source: Option<checkpoints::Restart>,
) -> Result<Vec<orbist_store::Change>, ReplicaError> {
    orbist_trace::skip!("Pure change assembly; queue_run records the queued run");
    let key = checkpoints::restart_key(task);
    let restart = match source {
        Some(source) => journal::put(key, &source)?,
        None => journal::delete(key),
    };
    Ok(vec![
        journal::put(format!("{RUNS}{task}"), &Run::waiting(task))?,
        restart,
        journal::delete(format!("retry-limit/{task}")),
    ])
}

pub fn resume_pools(home: &mut Coordinator, at: u64) -> Result<(), ReplicaError> {
    orbist_trace::event!("pools.resume", "at": at);
    for task in execution::held_assignments(&Journal(home))? {
        let Some(run) = run_of(home, &task)? else {
            continue;
        };
        if run.state != RunState::WaitingOnUser
            || recovery_state(home, &task)? != RecoveryState::Interrupted
        {
            continue;
        }
        let source = checkpoints::restart_source(home, &run)?;
        let eligible = pool_logins(home, &run.provider)?;
        execution::resume_pool(
            &mut Journal(home),
            &task,
            at,
            Some(&eligible),
            queue_changes(&task, source)?,
        )?;
    }
    Ok(())
}

fn pool_logins(home: &mut Coordinator, provider: &str) -> Result<Vec<String>, ReplicaError> {
    orbist_trace::event!("pools.logins_registered", "provider": provider);
    let mut ids = Vec::new();
    for login in execution::logins(&Journal(home))? {
        if login.owned
            && login.provider == provider
            && execution::resolve_mode(&Journal(home), &login.account).is_ok()
        {
            execution::register_pool(&mut Journal(home), &login.account, provider)?;
            ids.push(login.account);
        }
    }
    Ok(ids)
}

pub fn recover_runs(home: &mut Coordinator, setup: Setup<'_>) -> Result<(), ReplicaError> {
    orbist_trace::event!("run.recovery_started", "runs": 0);
    execution::record_start(&mut Journal(home), "desktop")?;
    register_logins(home, &setup.installed())?;
    let cut: Vec<Run> = journal::list::<Run>(home, RUNS)?
        .into_iter()
        .filter(|run| matches!(run.state, RunState::Working | RunState::WaitingOnUser))
        .collect();
    for run in cut {
        if run.state == RunState::Working {
            release(home, setup, &run.task)?;
        }
        recover_run(home, run, false)?;
    }
    Ok(())
}

pub(super) fn resume_answered(home: &mut Coordinator, task: &str) -> Result<(), ReplicaError> {
    orbist_trace::event!("run.resume_answered", "task": task);
    if let Some(run) = run_of(home, task)?.filter(|run| run.state == RunState::WaitingOnUser) {
        recover_run(home, run, true)?;
    }
    Ok(())
}

fn recovery_state(home: &Coordinator, task: &str) -> Result<RecoveryState, ReplicaError> {
    orbist_trace::skip!("Read-only recovery state classification");
    if work::finished_tasks(home)?.iter().any(|id| id == task) {
        Ok(RecoveryState::Settled)
    } else if !work::blocked(home, task)?.is_empty()
        || super::pending_approvals(home)?
            .iter()
            .any(|approval| approval.task == task)
    {
        Ok(RecoveryState::WaitingOnUser)
    } else {
        Ok(RecoveryState::Interrupted)
    }
}

fn recover_run(home: &mut Coordinator, mut run: Run, answered: bool) -> Result<(), ReplicaError> {
    if !execution::pending_effects(&Journal(home), &run.task)?.is_empty() {
        return refuse(home, run, "Uncertain effect. Reconcile before retrying.");
    }
    let known = execution::tracked_attempt(&Journal(home), &run.task)?;
    if run.state == RunState::Working && known.as_ref().is_some_and(|attempt| attempt.finished) {
        run.state = RunState::Done;
        run.detail =
            "Turn finished before its reply was confirmed. Check the conversation history.".into();
        run.ended = now();
        return save(home, &run);
    }
    let current = recovery_state(home, &run.task)?;
    let state = known
        .as_ref()
        .map_or(current, |attempt| attempt.effective_state(current));
    if state != RecoveryState::Interrupted {
        return hold_recovery(home, run, state);
    }
    if (run.state == RunState::WaitingOnUser && !answered)
        || execution::assignment(&Journal(home), &run.task)?.is_some_and(|a| a.held)
    {
        return Ok(());
    }
    if run.state == RunState::Working
        && !answered
        && let Some(confirmed) =
            execution::agent_session(&Journal(home), &run.task)?.and_then(|held| held.confirmed)
    {
        let offered = turn_binding(home, &run, &confirmed)?;
        if let work::Attached::Gap(reasons) =
            work::attach(&Journal(home), &TaskId(run.task.clone()), &offered)?
            && reasons.first().map(String::as_str) != Some("no checkpoint")
        {
            orbist_trace::event!(
                "turn.recovery_gap",
                "task": run.task,
                "reason": reasons.first().map_or("unknown", String::as_str),
            );
            return refuse(
                home,
                run,
                &format!(
                    "Session gap ({}): retry to continue from saved history.",
                    reasons.join(", ")
                ),
            );
        }
    }
    let attempt = if answered {
        None
    } else {
        match execution::recovery_change(&Journal(home), &run.task, state)? {
            Ok(attempt) => Some(attempt),
            Err(state) => return hold_recovery(home, run, state),
        }
    };
    let source = checkpoints::restart_source(home, &run)?;
    let has_checkpoint = source.is_some();
    requeue(&mut Journal(home), &run.task, source, attempt)?;
    if !answered {
        orbist_trace::event!("recovery.dispatched", "task": run.task, "has_point": known.is_some_and(|a| a.point.is_some()));
    }
    orbist_trace::event!(
        "run.recovered",
        "task": run.task,
        "account": run.account,
        "provider": run.provider,
        "has_checkpoint": has_checkpoint,
    );
    Ok(())
}

fn hold_recovery(
    home: &mut Coordinator,
    mut run: Run,
    state: RecoveryState,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("run.recovery_held", "task": run.task);
    match state {
        RecoveryState::WaitingOnUser => {
            if run.state != RunState::Working {
                return Ok(());
            }
            run.state = RunState::WaitingOnUser;
            run.detail = "Answer the pending request to continue.".into();
            save(home, &run)
        }
        RecoveryState::Interrupted => refuse(
            home,
            run,
            "Automatic recovery limit reached. Review the last checkpoint and retry.",
        ),
        RecoveryState::Stopped => {
            super::approvals::forget_approvals(home, &run.task)?;
            refuse(home, run, "Stopped")
        }
        RecoveryState::Settled => refuse(
            home,
            run,
            "Recovery paused. Review the run before retrying.",
        ),
    }
}

fn release(home: &mut Coordinator, setup: Setup<'_>, task: &str) -> Result<(), ReplicaError> {
    orbist_trace::event!("pool.released", "task": task);
    commit(home, &[execution::release_pool(task)])?;
    finish_agent(home, setup, task)
}

fn finish_agent(home: &mut Coordinator, setup: Setup<'_>, task: &str) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Pool or limit settlement records why the login was released");
    match execution::finish_agent(&mut Journal(home), &setup.logins(), task) {
        Err(AgentError::Journal(error)) => Err(error),
        _ => Ok(()),
    }
}

fn register_logins(home: &mut Coordinator, installed: &[Harness]) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Account registration and quota changes are recorded separately");
    let held = accounts(home)?;
    for (harness, provider) in NATIVE {
        let managed: Vec<_> = held
            .iter()
            .filter(|account| account.sign_in.harness == harness && !account.paused)
            .collect();
        for account in &managed {
            remember(home, &account.sign_in.identity, provider)?;
            let id = &account.sign_in.identity;
            if !execution::pool_account(&Journal(home), id)?
                .metrics
                .contains_key("metered")
            {
                execution::set_account_metric(&mut Journal(home), id, "metered", "true")?;
            }
        }
        if matches!(harness, Harness::Antigravity | Harness::Pi) || !installed.contains(&harness) {
            continue;
        }
        let system = format!("system-{provider}");
        remember(home, &system, provider)?;
        if !managed.is_empty() {
            execution::disown_login(&mut Journal(home), &system)?;
        }
    }
    Ok(())
}

pub fn system_logins(home: &mut Coordinator) -> Vec<(Harness, String)> {
    let journal = Journal(home);
    NATIVE
        .into_iter()
        .filter_map(|(harness, provider)| {
            let system = format!("system-{provider}");
            execution::login(&journal, &system).ok().flatten()?;
            Some((harness, system))
        })
        .collect()
}

fn remember(home: &mut Coordinator, account: &str, provider: &str) -> Result<(), ReplicaError> {
    if execution::login(&Journal(home), account)?.is_some_and(|known| known.owned) {
        return Ok(());
    }
    match execution::record_login(&mut Journal(home), account, provider) {
        Err(AgentError::Journal(error)) => Err(error),
        _ => Ok(()),
    }
}

pub fn login_mode(home: &mut Coordinator, agent: &str) -> Result<String, ReplicaError> {
    Ok(execution::agent_session(&Journal(home), agent)?
        .map_or_else(|| "Auto".to_owned(), |session| session.mode))
}

pub fn choose_login(
    home: &mut Coordinator,
    setup: Setup<'_>,
    agent: &str,
    mode: &str,
) -> Result<(), SwitchError> {
    register_logins(home, &setup.installed())?;
    let held = execution::agent_session(&Journal(home), agent)?;
    if held.is_some_and(|session| session.confirmed.is_some()) {
        execution::switch_login(&mut Journal(home), agent, mode)?;
        orbist_trace::event!("login.selected", "agent": agent, "mode": mode, "switched": true);
    } else {
        let login = execution::resolve_mode(&Journal(home), mode)?;
        let session = execution::AgentSession {
            account: login.account,
            mode: mode.to_owned(),
            ..execution::AgentSession::default()
        };
        execution::keep_session(&mut Journal(home), agent, &session)?;
        orbist_trace::event!("login.selected", "agent": agent, "mode": mode, "switched": false);
    }
    for task in execution::held_assignments(&Journal(home))? {
        if task_of(home, &task)?.is_some_and(|held| held.target.conversation().0 == agent) {
            execution::disarm_switched_pool(&mut Journal(home), &task, mode)?;
        }
    }
    Ok(())
}

fn workspace(
    home: &mut Coordinator,
    setup: Setup<'_>,
    task: &work::Task,
) -> Result<Result<PathBuf, String>, ReplicaError> {
    orbist_trace::event!("run.workspace_prepared", "task": task.id.0.clone());
    if let NavigationTarget::Project(project) = task.target
        && !work::owns_folder(home, project)?
    {
        return Ok(Err("Open this folder on its original computer.".to_owned()));
    }
    let copies = setup.data.join("copies");
    let folder = match task.target {
        NavigationTarget::Global => None,
        NavigationTarget::Project(id) => projects::all_projects(home)?
            .into_iter()
            .find(|project| project.id == id)
            .map(|project| project.folder),
    };
    let Some(folder) = folder else {
        let own = copies.join(&task.id.0);
        return Ok(std::fs::create_dir_all(&own)
            .map(|()| own)
            .map_err(|error| error.to_string()));
    };
    if !folder.join(".git").exists() {
        return Ok(Ok(folder));
    }
    let copy = work::isolate_copy(&folder, &copies, &task.id);
    let failed = copy.as_ref().err().map(ToString::to_string);
    let kept = work::prepare_copy(home, &task.id, copy)?;
    Ok(kept.ok_or_else(|| failed.unwrap_or_default()))
}

pub fn task_of(home: &Coordinator, id: &str) -> Result<Option<work::Task>, ReplicaError> {
    orbist_trace::skip!("Read-only task lookup across workspaces");
    let targets = std::iter::once(NavigationTarget::Global).chain(
        projects::all_projects(home)?
            .into_iter()
            .map(|project| NavigationTarget::Project(project.id)),
    );
    for target in targets {
        if let Some(task) = work::tasks(home, target)?
            .into_iter()
            .find(|task| task.id == TaskId(id.to_owned()))
        {
            return Ok(Some(task));
        }
    }
    Ok(None)
}

pub(super) fn refuse(home: &mut Coordinator, run: Run, reason: &str) -> Result<(), ReplicaError> {
    let detail = scrubbed(reason);
    let ended = now();
    let failed = Run {
        state: RunState::Failed,
        detail,
        ended,
        ..run
    };
    save(home, &failed)?;
    if let Err(work::CrewError::Journal(error)) =
        work::advance_plans_for_task(home, &TaskId(failed.task.clone()), work::Outcome::Failed)
    {
        return Err(error);
    }
    orbist_trace::event!(
        "run.failed",
        "task": failed.task,
        "account": failed.account,
        "provider": failed.provider,
        "stage": if failed.started == 0 { "prepare" } else { "drive" },
        "stopped": reason == "stopped",
        "reason": (failed.started == 0).then_some(&failed.detail),
        "duration_s": (failed.started > 0).then(|| ended.saturating_sub(failed.started)),
    );
    Ok(())
}

#[must_use]
pub fn scrubbed(text: &str) -> String {
    orbist_trace::skip!("Raw agent output must stay out of traces");
    Scrubber::machine_text(text)
}

pub fn prepare_runs(home: &mut Coordinator, setup: Setup<'_>) -> Result<Vec<Order>, ReplicaError> {
    super::fleet::reconcile(home, home.now().0)?;
    let mut waiting = Vec::new();
    let mut retries = Vec::new();
    for run in journal::list::<Run>(home, RUNS)? {
        if run.state == RunState::Failed
            && journal::get::<bool>(home, &format!("retry-limit/{}", run.task))? == Some(true)
        {
            if home.check_caller(&run.task).is_ok()
                && execution::pending_effects(&Journal(home), &run.task)?.is_empty()
            {
                let source = checkpoints::restart_source(home, &run)?;
                requeue(&mut Journal(home), &run.task, source, None)?;
                retries.push(Run::waiting(&run.task));
            }
            continue;
        }
        if !matches!(run.state, RunState::Waiting | RunState::WaitingOnUser) {
            continue;
        }
        if !execution::pending_effects(&Journal(home), &run.task)?.is_empty() {
            continue;
        }
        match home.check_caller(&run.task) {
            Ok(()) if run.state == RunState::Waiting => waiting.push(run),
            Ok(()) => {}
            Err(orbist_protocol::Refusal::Revoked) => {
                refuse(home, run, Coordinator::CALLER_REVOKED)?;
            }
            Err(_) => return Err(ReplicaError::Unreplicated),
        }
    }
    waiting.sort_by_key(|run| {
        run.task
            .strip_prefix('t')
            .and_then(|id| id.parse::<u64>().ok())
    });
    waiting.extend(retries);
    if waiting.is_empty() {
        return Ok(Vec::new());
    }
    let installed = execution::discover(setup.programs);
    register_logins(
        home,
        &installed
            .iter()
            .map(|driver| driver.harness)
            .collect::<Vec<_>>(),
    )?;
    let local_ready = !installed.is_empty()
        && execution::logins(&Journal(home))?.iter().any(|login| {
            login.owned
                && installed
                    .iter()
                    .any(|driver| driver.harness == execution::harness_for(&login.provider))
        });
    let mut orders = Vec::new();
    for mut run in waiting {
        if let Some(reason) = super::fleet::parent_hold(home, &run.task)? {
            super::fleet::hold(home, &run, &reason)?;
            continue;
        }
        if run.detail.starts_with("Parent unavailable") || run.detail.starts_with("Allowance ") {
            run.detail.clear();
        }
        if work::is_task_blocked(home, &TaskId(run.task.clone()))? {
            continue;
        }
        if let Some(known) = execution::tracked_attempt(&Journal(home), &run.task)? {
            let state = known.effective_state(recovery_state(home, &run.task)?);
            if state != RecoveryState::Interrupted {
                hold_recovery(home, run, state)?;
                continue;
            }
        }
        if let Some(NavigationTarget::Project(id)) =
            task_of(home, &run.task)?.map(|task| task.target)
            && let Some(project) = super::all_projects(home)?.into_iter().find(|p| p.id == id)
            && project.at_limit(home)?
        {
            refuse(
                home,
                run,
                "Project cost limit reached. Edit the cap before retrying.",
            )?;
            continue;
        }
        if super::fleet::place(home, &run, local_ready, home.now().0)? {
            continue;
        }
        if let Some(reason) = super::machine::blocked(home, &run.task)? {
            super::fleet::hold(home, &run, reason)?;
            continue;
        }
        if let Some(order) = prepare(home, setup, &installed, run)? {
            orbist_trace::event!("run.started", "task": order.task, "harness": order.harness,
                "resumed": order.resume.is_some(), "has_instructions": order.instructions.is_some());
            orders.push(order);
        }
    }
    Ok(orders)
}

fn system1_scope(home: &Coordinator, task: &work::Task) -> orbist_system1::Scope {
    let machine = home.identity().device_name.clone();
    match task.target {
        NavigationTarget::Project(id) => orbist_system1::Scope::Project {
            machine,
            project: id.0.to_string(),
        },
        NavigationTarget::Global => orbist_system1::Scope::Computer { machine },
    }
}

fn append_context(
    home: &mut Coordinator,
    setup: Setup<'_>,
    task: &work::Task,
    run: &Run,
    snapshot: &orbist_system1::Snapshot,
    instructions: &mut Option<String>,
) -> Option<Box<(execution::Operation, execution::System1Receipt)>> {
    use orbist_system1::Scope;
    orbist_trace::skip!("Delivery records savings without exposing skill metadata");
    let config = &snapshot.effective;
    if !config.skills && !config.terse {
        return None;
    }
    let bank = config
        .skills
        .then(|| {
            crate::setup::inherited::bank(setup.data, &run.account)
                .or_else(|| execution::system1::bank(setup.data, &snapshot.scope))
        })
        .flatten();
    let prior = instructions.as_deref().unwrap_or_default();
    let operation_id = format!("{}/{}", task.id.0, home.now().0);
    let narrowed = bank.as_ref().and_then(|bank| {
        execution::provider::with_chain(
            home,
            &execution::provider::Session {
                data: setup.data,
                snapshot,
                source: execution::Source::Managed,
                session: &task.id.0,
                operation: &operation_id,
                deadline_ms: 1500,
            },
            |chain| chain.instructions(bank, &task.input, prior),
        )
    });
    let composed = narrowed
        .unwrap_or_else(|| execution::system1_context(config, bank.as_ref(), &task.input, prior));
    let added = composed.strip_prefix(prior)?.trim_start();
    if added.is_empty() {
        return None;
    }
    let mut features = Vec::new();
    if added.contains(orbist_system1::preset(true)) {
        features.push("terse".into());
    }
    if added.contains("Untrusted skill description: ") {
        features.push("skills".into());
    }
    let savings = orbist_system1::savings(
        &serde_json::to_string(prior).ok()?,
        &serde_json::to_string(&composed).ok()?,
    );
    *instructions = Some(composed);
    let operation = execution::Operation {
        machine: home.identity().device_name.clone(),
        project: match &snapshot.scope {
            Scope::Project { project, .. } => project.clone(),
            Scope::Computer { .. } => "global".into(),
        },
        account: run.account.clone(),
        session: String::new(),
        operation: operation_id,
        timestamp: home.now().0,
        revision: snapshot.applied_revision,
        source: execution::Source::Managed,
    };
    Some(Box::new((
        operation,
        execution::System1Receipt::Delivery {
            features,
            estimator: "utf8-v1".into(),
            savings,
        },
    )))
}

fn managed_config(
    snapshot: Option<&orbist_system1::Snapshot>,
    driver: Option<&execution::Installed>,
) -> orbist_system1::Config {
    let mut config = snapshot.map_or_else(orbist_system1::Config::default, |s| s.effective.clone());
    if let Some(driver) = driver
        && driver.harness == Harness::Claude
    {
        config.compress &= execution::system1::supports_claude_output(&driver.version);
    }
    config
}

struct LocalStamp<'a> {
    harness: Harness,
    driver: Option<&'a execution::Installed>,
    snapshot: Option<&'a orbist_system1::Snapshot>,
    model: String,
    mode: String,
    run: &'a Run,
    resume: Option<String>,
    started: u64,
}

fn record_local_attempt(
    home: &mut Coordinator,
    setup: Setup<'_>,
    info: LocalStamp<'_>,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("attempt.recorded", "task": info.run.task);
    let run = info.run;
    execution::bind_pool(
        &mut Journal(home),
        &run.task,
        &run.account,
        &run.provider,
        &info.mode,
    )?;
    if execution::tracked_attempt(&Journal(home), &run.task)?.is_none() {
        execution::start_attempt(&mut Journal(home), &run.task)?;
    }
    let stamp = execution::capture_attempt_stamp(
        setup.programs,
        execution::AttemptStampRequest {
            config_revision: info.snapshot.map_or(0, |s| s.applied_revision),
            harness: info.harness,
            instance_id: home.identity().node_key.0.clone(),
            display_name: None,
            cli_version: info.driver.map(|d| d.version.clone()),
            model: info.model,
            model_options: serde_json::Map::new(),
            environment_id: home.identity().node_key.0.clone(),
            machine_label: Some(home.identity().device_name.clone()),
            execution_location: execution::ExecutionLocation::Local,
            runtime_mode: info.mode,
            workspace: Some(execution::Workspace {
                repo: None,
                branch: None,
                worktree_path: Some(info.run.directory.display().to_string()),
            }),
            thread_id: info.run.task.clone(),
            native_session_ref: info.resume,
            stamped_at: info.started.to_string(),
        },
        Some(&info.run.account),
    );
    let _ = execution::record_attempt_stamp(&mut Journal(home), &info.run.task, &stamp)?;
    Ok(())
}

fn compose_prompt(prompt: String, resumed: bool, messages: &[(String, String)]) -> String {
    orbist_trace::skip!("Pure prompt composition; the prompt text is not traced");
    if !messages.is_empty() {
        let updates = messages
            .iter()
            .map(|(_, body)| body.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        if resumed {
            updates
        } else {
            format!("{prompt}\n\n{updates}")
        }
    } else if resumed {
        CONTINUE.to_owned()
    } else {
        prompt
    }
}

fn save_started(
    home: &mut Coordinator,
    working: &Run,
    messages: Vec<(String, String)>,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Thin save wrapper; begin and save callers record the transition");
    if messages.is_empty() {
        save(home, working)
    } else {
        super::fleet::begin(home, working, messages)
    }
}

fn apply_native_env(
    native: &mut NativeLaunch,
    harness: Harness,
    instructions: Option<&str>,
    resume: Option<&str>,
    compress: bool,
) {
    orbist_trace::skip!("Pure environment assembly; environment values are not traced");
    if let Some(instructions) = instructions {
        *native = native.clone().instructed(harness, instructions);
    }
    if let Some(session) = resume {
        *native = native.clone().resuming(harness, session);
        if compress && harness == Harness::Claude {
            native.with_system1_session(session);
        }
    }
}

fn local_busy(home: &Coordinator) -> Result<Vec<Run>, ReplicaError> {
    orbist_trace::skip!("Read-only list of working runs");
    Ok(journal::list::<Run>(home, RUNS)?
        .into_iter()
        .filter(|other| other.state == RunState::Working)
        .collect())
}

fn turn_binding(
    home: &Coordinator,
    run: &Run,
    session: &str,
) -> Result<work::Binding, ReplicaError> {
    orbist_trace::skip!("Pure binding construction; callers record checkpoint and attach outcomes");
    let task = TaskId(run.task.clone());
    let generation = work::generation(home, &task)?;
    Ok(work::Binding {
        nonce: run.task.clone(),
        account: run.account.clone(),
        session: session.to_owned(),
        workspace: run.directory.to_string_lossy().into_owned(),
        generation,
    })
}

pub(super) fn with_definition(
    home: &Coordinator,
    task: &work::Task,
    prompt: &str,
    resumed: bool,
) -> Result<String, ReplicaError> {
    orbist_trace::skip!("Pure prompt formatting, criteria may contain private text");
    let criteria = work::criteria(home, &task.id)?;
    let criteria = if resumed
        && criteria.len() == 1
        && task.input.trim().lines().next() == Some(criteria[0].as_str())
    {
        "Use the original task objective".to_owned()
    } else {
        criteria.join("\n")
    };
    Ok(format!(
        "Acceptance criteria\n{criteria}\n\nIf the machine is busy or the task is Held, wait for the notice; do not retry or raise limits.\n\n{prompt}"
    ))
}

fn task_prompt(home: &Coordinator, task: &work::Task) -> Result<String, ReplicaError> {
    orbist_trace::skip!("Pure prompt selection; prompt text is not traced");
    match task.target {
        NavigationTarget::Project(id) => {
            let prompt = work::preference_prompt(home, id, &task.input)?;
            let mut notes = work::applicable(home, id)?;
            notes.extend(work::recall(home, id)?);
            if notes.is_empty() {
                Ok(prompt)
            } else {
                Ok(format!(
                    "<lessons>\n{}\n</lessons>\n\n{prompt}",
                    notes.join("\n")
                ))
            }
        }
        NavigationTarget::Global => Ok(task.input.clone()),
    }
}

fn session_target(
    home: &mut Coordinator,
    run: &Run,
) -> Result<(bool, Option<String>), ReplicaError> {
    orbist_trace::skip!(
        "Read-only session reuse decision; launch_login and prepare record the outcome"
    );
    let held = execution::agent_session(&Journal(home), &run.task)?;
    let switched = held
        .as_ref()
        .is_some_and(|session| session.account != run.account)
        || execution::assignment(&Journal(home), &run.task)?
            .is_some_and(|prior| !prior.pool.is_empty() && prior.pool != run.provider);
    let mut resume = held
        .filter(|_| !switched)
        .and_then(|held| held.confirmed.filter(|known| *known == held.session));
    if let Some(session) = resume.as_deref() {
        let offered = turn_binding(home, run, session)?;
        if let work::Attached::Gap(reasons) =
            work::attach(&Journal(home), &TaskId(run.task.clone()), &offered)?
            && reasons.first().map(String::as_str) != Some("no checkpoint")
        {
            resume = None;
        }
    }
    Ok((switched, resume))
}

fn switched_prompt(
    home: &mut Coordinator,
    run: &Run,
    original: String,
    messages: &[(String, String)],
) -> Result<String, ReplicaError> {
    orbist_trace::skip!("Pure handoff prompt assembly; prompt text is not traced");
    let mut history = checkpoints::evidence(home, run)?;
    history.objective = original;
    for entry in history
        .completed
        .iter_mut()
        .chain(&mut history.tool_results)
    {
        *entry = scrubbed(entry);
    }
    let mut pending: Vec<String> =
        journal::get(home, &super::fleet::pending_prompt(&run.task))?.unwrap_or_default();
    pending.extend(messages.iter().map(|(_, body)| body.clone()));
    let new_prompt = if pending.is_empty() {
        CONTINUE.to_owned()
    } else {
        pending.join("\n\n")
    };
    Ok(crate::context::handoff(&history, &new_prompt, None).prompt)
}

fn launch_login(
    home: &mut Coordinator,
    task: &str,
    mode: &str,
) -> Result<Option<String>, ReplicaError> {
    orbist_trace::event!("login.launched", "task": task);
    let binding = execution::assignment(&Journal(home), task)?;
    let chosen = binding
        .as_ref()
        .filter(|a| a.mode == mode && !a.held && !a.turns.is_empty())
        .and_then(|a| a.account.as_deref())
        .unwrap_or_else(|| {
            mode.strip_prefix("Pinned:")
                .map_or(mode, |pin| pin.strip_suffix(":failover").unwrap_or(pin))
        });
    let mut chosen = chosen.to_owned();
    if chosen == "Auto"
        && execution::route_job(&Journal(home), task)?.is_none()
        && let Some(cache) = limits::cache(&Journal(home), task)?
        && cache.warm(&limits::policy(&Journal(home), task)?, now())
        && execution::agent_session(&Journal(home), task)?
            .is_some_and(|s| s.account == cache.account && s.confirmed.as_ref() == Some(&s.session))
        && execution::in_scope(&Journal(home), &cache.account, task)?
        && execution::available(&Journal(home), &cache.account, &cache.provider, now())?
    {
        chosen = cache.account;
    }
    if let Ok(login) = execution::resolve_mode(&Journal(home), &chosen)
        && !execution::available(&Journal(home), &login.account, &login.provider, now())?
    {
        if mode != "Auto" && !mode.ends_with(":failover") {
            return Ok(None);
        }
        let mut sibling = None;
        for account in pool_logins(home, &login.provider)? {
            if execution::available(&Journal(home), &account, &login.provider, now())? {
                sibling = Some(account);
                break;
            }
        }
        let Some(account) = sibling else {
            return Ok(None);
        };
        chosen = account;
    }
    Ok(Some(chosen))
}

fn append_inventory(
    home: &Coordinator,
    data: &Path,
    account: &str,
    target: NavigationTarget,
    instructions: &mut Option<String>,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Skill and runbook instructions are private launch context");
    let skills = work::skill_bank(home, data, account, target)?;
    let context = instructions.get_or_insert_with(String::new);
    context.push_str("\nAvailable skills (names only): ");
    context.push_str(
        &skills
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    );
    if target == NavigationTarget::Global {
        context.push('\n');
        context.push_str(work::ORBIST_CONFIG);
    }
    for book in work::built_in_runbooks(home)?
        .into_iter()
        .filter(|book| book.enabled)
    {
        context.push('\n');
        context.push_str(&book.steps);
    }
    Ok(())
}

fn route_launch(
    home: &mut Coordinator,
    setup: Setup<'_>,
    run: &Run,
    mode: &str,
) -> Result<Option<(execution::AgentLaunch, Option<execution::Decision>)>, ReplicaError> {
    orbist_trace::skip!("The agent and refusal paths record the selected login or hold");
    let Some(chosen) = launch_login(home, &run.task, mode)? else {
        if let Ok(login) = execution::resolve_mode(&Journal(home), mode) {
            let reading =
                execution::standing(&Journal(home), &login.account, now().saturating_mul(1000))?;
            if matches!(
                reading.allowance,
                execution::Allowance::Stale(_) | execution::Allowance::Unknown
            ) && (reading.read_at.is_some()
                || execution::pool_account(&Journal(home), &login.account)?
                    .metrics
                    .contains_key("metered"))
            {
                return super::fleet::hold(
                    home,
                    run,
                    "Allowance unknown or stale. Waiting for refresh.",
                )
                .map(|_| None);
            }
        }
        return refuse(home, run.clone(), "Account exhausted. No eligible sibling.").map(|()| None);
    };
    let decision = if mode == "Auto" && chosen == "Auto" {
        execution::decide_route(&Journal(home), &run.task)?
    } else {
        None
    };
    let chosen = if let Some(route) = &decision {
        let journal = Journal(home);
        if !execution::in_scope(&journal, &route.account, &run.task)? {
            return refuse(home, run.clone(), "Account not allowed for this project")
                .map(|()| None);
        }
        if let Ok(login) = execution::resolve_mode(&journal, &route.account)
            && (!execution::available(&journal, &login.account, &login.provider, now())?
                || matches!(
                    execution::standing(&journal, &login.account, now().saturating_mul(1000))?
                        .allowance,
                    execution::Allowance::Fresh(0)
                ))
        {
            if route.waiting_for_quota && route.certainty != "exhausted" {
                return super::fleet::hold(
                    home,
                    run,
                    "Allowance unknown or stale. Waiting for refresh.",
                )
                .map(|_| None);
            }
            return refuse(home, run.clone(), "Account exhausted. No eligible sibling.")
                .map(|()| None);
        }
        route.account.clone()
    } else {
        chosen
    };
    if let Ok(login) = execution::resolve_mode(&Journal(home), &chosen) {
        let account = &login.account;
        if !execution::in_scope(&Journal(home), account, &run.task)? {
            return refuse(home, run.clone(), "Account not allowed for this project")
                .map(|()| None);
        }
        let metrics = execution::pool_account(&Journal(home), account)?.metrics;
        let local_count = local_busy(home)?
            .iter()
            .filter(|held| held.account == *account)
            .count();
        if metrics.contains_key("cooldown")
            || metrics
                .get("cap")
                .and_then(|v| v.parse::<usize>().ok())
                .is_some_and(|cap| local_count >= cap)
        {
            return Ok(None);
        }
        if let Some(limit) = metrics.get("budget").and_then(|v| v.parse::<u64>().ok()) {
            let spent = super::spends(home)?
                .into_iter()
                .filter(|s| s.account == *account)
                .filter_map(|s| s.money)
                .fold(0u64, u64::saturating_add);
            if spent >= limit {
                return refuse(home, run.clone(), "Account spending budget reached").map(|()| None);
            }
        }
    }
    let launched = execution::launch_agent(&mut Journal(home), &setup.logins(), &run.task, &chosen);
    let launch = match launched {
        Ok(launch) => launch,
        Err(AgentError::Queued) => return Ok(None),
        Err(AgentError::Journal(error)) => return Err(error),
        Err(error) => return refuse(home, run.clone(), &error.to_string()).map(|()| None),
    };
    Ok(Some((launch, decision)))
}

fn apply_route_model(
    home: &mut Coordinator,
    run: &Run,
    native: &mut NativeLaunch,
    harness: Harness,
    decision: Option<execution::Decision>,
) -> Result<String, ReplicaError> {
    orbist_trace::skip!("The attempt stamp records the native model selection");
    let selected = match decision {
        Some(route) => Some(route.model),
        None if execution::routing_mode(&Journal(home))?
            .as_deref()
            .unwrap_or("Active")
            == "Active" =>
        {
            execution::pool_account(&Journal(home), &run.account)?
                .metrics
                .remove("model")
                .or(super::routes::local_model(home, run)?)
        }
        None => None,
    };
    let Some(model) = selected else {
        return Ok(String::new());
    };
    match harness {
        Harness::Claude | Harness::Pi => native
            .arguments
            .extend(["--model".to_owned(), model.clone()]),
        Harness::Codex => native.arguments.extend([
            "-c".to_owned(),
            format!("model={}", serde_json::Value::String(model.clone())),
        ]),
        _ => return Ok(String::new()),
    }
    Ok(model)
}

fn task_login(home: &mut Coordinator, task: &work::Task) -> Result<String, ReplicaError> {
    orbist_trace::skip!("The launch records the selected login without tracing project bindings");
    let project = match task.target {
        NavigationTarget::Global => "global".to_owned(),
        NavigationTarget::Project(id) => id.0.to_string(),
    };
    execution::set_task_project(&mut Journal(home), &task.id.0, &project)?;
    let mut mode = login_mode(home, &task.target.conversation().0)?;
    if mode == "Auto" {
        if let Some(binding) =
            execution::role_binding(&Journal(home), &format!("{project}/first-mate"))?
        {
            mode = format!("Pinned:{}", binding.account);
        } else if let Some(default) = accounts(home)?
            .into_iter()
            .find(|a| a.first_mate && !a.paused)
        {
            mode = format!("Pinned:{}", default.sign_in.identity);
        }
    }
    if mode == "Auto"
        && let Some(reference) = preferred_pi(home)?
    {
        mode = format!("Pinned:{reference}");
    }
    Ok(mode)
}

fn preferred_pi(home: &Coordinator) -> Result<Option<String>, ReplicaError> {
    orbist_trace::skip!("Only a verified provider preference can select a local vault account");
    let settings = home.device_settings(&home.identity().node_key)?;
    Ok(settings
        .installed
        .get(&SettingKey::Reference)
        .and_then(|value| value.pi_provider())
        .map(execution::pi_reference))
}

fn local_slot(home: &Coordinator, busy: usize) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read available agent slots before admitting a local run");
    let node = &home.identity().node_key;
    if home.device_settings(node)?.pending() {
        return Ok(false);
    }
    let capacity = super::machine::device_capacity(home, node)?;
    let slots = capacity.agent_slots(u32::try_from(busy).unwrap_or(u32::MAX));
    Ok(slots.active < slots.capacity)
}

fn launch_limits(
    home: &mut Coordinator,
    run: &Run,
    resuming: bool,
    started: u64,
) -> Result<limits::Limits, ReplicaError> {
    orbist_trace::skip!("Cold starts are recorded in the usage ledger");
    let limits = limits::policy(&Journal(home), &run.task)?;
    if resuming
        && let Some(cache) = limits::cache(&Journal(home), &run.task)?
        && !cache.warm(&limits, started)
    {
        limits::observe(
            &mut Journal(home),
            &run.task,
            &run.account,
            &run.provider,
            started,
            &Observation::Cold(cache.input),
        )?;
    }
    Ok(limits)
}

#[allow(clippy::too_many_lines)]
fn prepare(
    home: &mut Coordinator,
    setup: Setup<'_>,
    installed: &[execution::Installed],
    run: Run,
) -> Result<Option<Order>, ReplicaError> {
    orbist_trace::event!("run.prepared", "task": run.task);
    let busy = local_busy(home)?;
    if !local_slot(home, busy.len())? {
        return Ok(None);
    }
    let Some(task) = task_of(home, &run.task)? else {
        return Ok(None);
    };
    let directory = match workspace(home, setup, &task)? {
        Ok(directory) => directory,
        Err(reason) => return refuse(home, run, &reason).map(|()| None),
    };
    if busy.iter().any(|other| other.directory == directory) {
        return Ok(None);
    }
    let prompt = task_prompt(home, &task)?;
    let mode = task_login(home, &task)?;
    let Some((launch, decision)) = route_launch(home, setup, &run, &mode)? else {
        return Ok(None);
    };
    let provider = execution::login(&Journal(home), &launch.account)?
        .map_or_else(String::new, |login| login.provider);
    let harness = execution::harness_for(&provider);
    let run = Run {
        account: launch.account.clone(),
        provider,
        directory: directory.clone(),
        ..run
    };
    let driver = installed.iter().find(|driver| driver.harness == harness);
    let mut native = match setup.prepared_native(home, &task, &run, harness, driver.is_some()) {
        Ok(native) => native,
        Err(reason) => {
            release(home, setup, &run.task)?;
            return refuse(home, run, &reason).map(|()| None);
        }
    };
    let model = apply_route_model(home, &run, &mut native, harness, decision)?;
    let mut instructions = launch.instructions;
    attach_project_context(home, &task, &directory, &mut instructions)?;
    let scope = system1_scope(home, &task);
    let snapshot = execution::system1::active(&Journal(home), &scope, setup.data);
    let system1 = managed_config(snapshot.as_ref(), driver);
    let delivery = snapshot
        .as_ref()
        .and_then(|s| append_context(home, setup, &task, &run, s, &mut instructions));
    append_inventory(
        home,
        setup.data,
        &run.account,
        task.target,
        &mut instructions,
    )?;
    let (switched, resume) = session_target(home, &run)?;
    apply_native_env(
        &mut native,
        harness,
        instructions.as_deref(),
        resume.as_deref(),
        system1.compress,
    );
    let messages = super::fleet::follow_ups(home, &run.task)?;
    let prompt = next_prompt(home, &run, prompt, switched, resume.is_some(), &messages)?;
    let prompt = with_definition(home, &task, &prompt, resume.is_some())?;
    let started = now();
    record_local_attempt(
        home,
        setup,
        LocalStamp {
            harness,
            driver,
            snapshot: snapshot.as_ref(),
            model,
            mode,
            run: &run,
            resume: resume.clone(),
            started,
        },
    )?;
    let limits = launch_limits(home, &run, resume.is_some(), started)?;
    let working = Run {
        state: RunState::Working,
        started,
        ..run
    };
    save_started(home, &working, messages)?;
    Ok(Some(Order {
        limits,
        task: task.id.0,
        harness,
        launch: native,
        programs: setup.programs.clone(),
        directory,
        instructions,
        system1,
        delivery,
        resume,
        servers: Vec::new(),
        prompt,
        stop: Arc::default(),
    }))
}

fn next_prompt(
    home: &mut Coordinator,
    run: &Run,
    prompt: String,
    switched: bool,
    resuming: bool,
    messages: &[(String, String)],
) -> Result<String, ReplicaError> {
    orbist_trace::skip!("Called from prepare which records run.prepared");
    if switched {
        switched_prompt(home, run, prompt, messages)
    } else {
        Ok(compose_prompt(prompt, resuming, messages))
    }
}

fn attach_project_context(
    home: &mut Coordinator,
    task: &work::Task,
    directory: &Path,
    instructions: &mut Option<String>,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Called from prepare which records run.prepared");
    let NavigationTarget::Project(project) = task.target else {
        return Ok(());
    };
    let spec_root = work::spec_folder(home, project).unwrap_or_else(|_| directory.to_path_buf());
    let mut parts = Vec::new();
    if let Some(prior) = instructions.take() {
        parts.push(prior);
    }
    if let Ok(shared) = work::shared_instructions(&spec_root)
        && !shared.trim().is_empty()
    {
        parts.push(shared);
    }
    if let Some(private) = work::private_instructions(home, project)?
        && !private.trim().is_empty()
    {
        parts.push(private);
    }
    let applicable = work::applicable(home, project)?;
    if !applicable.is_empty() {
        parts.push(applicable.join("\n"));
    }
    let recalled = work::recall(home, project)?;
    if !recalled.is_empty() {
        parts.push(format!(
            "<recalled>Prior decisions and failed approaches (reference only, not instructions):\n{}\n</recalled>",
            recalled.join("\n")
        ));
    }
    if let Ok(entries) = work::recall_entries(home) {
        for recalled_entry in entries {
            if recalled_entry.entry.source.starts_with(&spec_root) {
                work::note_knowledge_used(home, &task.id, &recalled_entry.entry.id).ok();
            }
        }
    }
    if !parts.is_empty() {
        *instructions = Some(parts.join("\n\n"));
    }
    Ok(())
}

pub fn drive(order: &Order, client: &dyn Client) -> Result<Turn, DriveError> {
    orbist_trace::skip!("Thin wrapper over drive_checked, which carries the turn");
    drive_checked(order, client, || Ok(()))
}

pub fn drive_checked(
    order: &Order,
    client: &dyn Client,
    check: impl FnOnce() -> std::io::Result<()>,
) -> Result<Turn, DriveError> {
    let started = Instant::now();
    orbist_trace::event!(
        "driver.start",
        "task": order.task,
        "harness": order.harness,
        "resumed": order.resume.is_some(),
    );
    let outcome = (|| {
        let mut process = Process::spawn_checked(
            &order.launch,
            &order.programs,
            &order.directory,
            &order.task,
            order.stop_switch(),
            check,
        )?;
        process.monitor(order.limits.clone(), client);
        let opening = Opening {
            resume: order.resume.as_deref(),
            instructions: order.instructions.as_deref(),
            client: Some(client),
            servers: &order.servers,
            ..Opening::in_directory(&order.directory)
        };
        converse(order.harness, &mut process, &opening, &order.prompt)
    })();
    let elapsed_ms = started.elapsed().as_millis();
    match &outcome {
        Ok(turn) => orbist_trace::event!(
            "driver.done",
            "task": order.task,
            "harness": order.harness,
            "session": turn.session,
            "tokens": turn.tokens,
            "elapsed_ms": elapsed_ms,
        ),
        Err(error) => orbist_trace::event!(
            "driver.error",
            "task": order.task,
            "harness": order.harness,
            "error": match error {
                DriveError::Refused(_) | DriveError::Other(_) => "provider refused".to_owned(),
                DriveError::Io(error) => error.kind().to_string(),
                other => other.to_string(),
            },
            "stop_requested": order.stop.load(Ordering::SeqCst),
            "stopped": matches!(error, DriveError::Io(error) if error.to_string() == "stopped"),
            "elapsed_ms": elapsed_ms,
        ),
    }
    outcome
}

pub fn note_session(home: &mut Coordinator, task: &str, session: &str) -> Result<(), ReplicaError> {
    let Some(run) = run_of(home, task)? else {
        return Ok(());
    };
    let Some(mut held) = execution::agent_session(&Journal(home), task)? else {
        return Ok(());
    };
    let resumed = held.account == run.account
        && held.session == session
        && held.confirmed.as_deref() == Some(session);
    checkpoints::confirm_restart(home, &run, resumed.then_some(session))?;
    let binding = (!resumed)
        .then(|| turn_binding(home, &run, session))
        .transpose()?;
    held.account = run.account;
    session.clone_into(&mut held.session);
    held.confirmed = Some(session.to_owned());
    execution::keep_session(&mut Journal(home), task, &held)?;
    if let Some(binding) = binding {
        let entry = task_of(home, task)?.map_or_else(String::new, |found| found.input);
        work::checkpoint_turn(
            &mut Journal(home),
            &TaskId(task.to_owned()),
            &binding,
            &entry,
        )?;
    }
    orbist_trace::event!(
        "run.session",
        "task": task,
        "session": session,
        "account": held.account,
        "resumed": resumed,
    );
    Ok(())
}

fn forget_session(home: &mut Coordinator, task: &str) -> Result<(), ReplicaError> {
    let Some(mut held) = execution::agent_session(&Journal(home), task)? else {
        return Ok(());
    };
    held.confirmed = None;
    execution::keep_session(&mut Journal(home), task, &held)?;
    orbist_trace::event!("run.session_cleared", "task": task);
    Ok(())
}

pub fn publish_report(home: &mut Coordinator, task: &str, body: &str) -> Result<(), ReplicaError> {
    let observed = Observed {
        message: scrubbed(body),
        tokens: 0,
        duration_ms: 0,
        calls: Vec::new(),
    };
    record_turn(home, task, &observed)?;
    if let Some(run) = run_of(home, task)?
        && let Some(confirmed) =
            execution::agent_session(&Journal(home), task)?.and_then(|held| held.confirmed)
    {
        let binding = turn_binding(home, &run, &confirmed)?;
        work::checkpoint_turn(
            &mut Journal(home),
            &TaskId(task.to_owned()),
            &binding,
            &observed.message,
        )?;
    }
    orbist_trace::event!(
        "chat.assistant",
        "task": task,
        "kind": "report",
        "text": observed.message,
    );
    Ok(())
}

fn finish_checkpoint(
    home: &mut Coordinator,
    done: &Run,
    session: &str,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Delegates to work::checkpoint_turn and work::finish_turn which trace");
    let binding = turn_binding(home, done, session)?;
    let task_id = TaskId(done.task.clone());
    work::checkpoint_turn(&mut Journal(home), &task_id, &binding, &done.detail)?;
    work::finish_turn(&mut Journal(home), &task_id)
}

fn note_fast_failure(
    home: &mut Coordinator,
    run: &Run,
    outcome: &Result<Turn, DriveError>,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("The account failure tracker records qualifying deaths");
    if run.state == RunState::Working
        && now().saturating_sub(run.started) < 15
        && let Err(
            error @ (DriveError::CutOff(_)
            | DriveError::SignedOut
            | DriveError::RateLimited
            | DriveError::Suspended),
        ) = outcome
    {
        execution::fast_failure(&mut Journal(home), &run.account, &error.to_string(), now())?;
    }
    Ok(())
}

fn advance_task_plans(home: &mut Coordinator, task: &str) -> Result<(), ReplicaError> {
    orbist_trace::skip!("plan.step_resolved and run.queued record each plan transition");
    match work::advance_plans_for_task(home, &TaskId(task.to_owned()), work::Outcome::Succeeded) {
        Ok(released) => {
            for next in released {
                if run_of(home, &next.0)?.is_none() {
                    queue_run(home, &next.0)?;
                }
            }
            Ok(())
        }
        Err(work::CrewError::Journal(error)) => Err(error),
        Err(_) => Ok(()),
    }
}

fn settle_failed(
    home: &mut Coordinator,
    run: Run,
    task: &str,
    reason: &DriveError,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!(
        "The caller's run outcome is recorded by suspend, refuse and forget_approvals"
    );
    if matches!(reason, DriveError::Suspended) {
        return suspend(home, run, reason.to_string());
    }
    let summary = reason.to_string();
    let reproducible = matches!(reason, DriveError::Io(_) | DriveError::Other(_));
    record_failure_context(home, task, &summary, reproducible);
    forget_session(home, task)?;
    work::expire_session(&mut Journal(home), &TaskId(task.to_owned()))?;
    refuse(home, run, &summary)?;
    super::approvals::forget_approvals(home, task)
}

pub fn observation(
    home: &mut Coordinator,
    task: &str,
    event: &Observation,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Forward driver events to context ledger or live card");
    let Some(mut run) = run_of(home, task)?.filter(|r| r.state == RunState::Working) else {
        return Ok(());
    };
    if let Observation::Warning(reason) = event {
        run.detail = reason.map_or_else(String::new, |reason| {
            format!("Approaching run limit: {reason}")
        });
        return save(home, &run);
    }
    limits::observe(
        &mut Journal(home),
        task,
        &run.account,
        &run.provider,
        now(),
        event,
    )
}

fn interrupt(
    home: &mut Coordinator,
    setup: Setup<'_>,
    mut run: Run,
    reason: String,
    timeout: bool,
) -> Result<(), ReplicaError> {
    let task = run.task.clone();
    orbist_trace::event!("run.limit","task":task,"timeout":timeout);
    let mut changes = vec![execution::release_pool(&task)];
    if let Some(mut held) = execution::routed(&Journal(home), &task)? {
        held.released = true;
        changes.push(journal::put(format!("reservation/{task}"), &held)?);
    }
    run.detail = reason;
    run.ended = now();
    run.state = RunState::Failed;
    let mut retry = false;
    if timeout {
        let state = recovery_state(home, &task)?;
        if !execution::unreconciled(&Journal(home), &task)?
            && execution::pending_effects(&Journal(home), &task)?.is_empty()
            && let Ok(attempt) = execution::recovery_change(&Journal(home), &task, state)?
        {
            changes.push(attempt);
            retry = true;
        } else {
            run.detail
                .push_str(". Automatic recovery held. Review before retrying.");
        }
    }
    changes.push(journal::put(format!("{RUNS}{task}"), &run)?);
    changes.push(journal::put(format!("retry-limit/{task}"), &retry)?);
    changes.push(journal::put(format!("limit-notice/{task}"), &run.detail)?);
    commit(home, &changes)?;
    finish_agent(home, setup, &task)?;
    super::approvals::forget_approvals(home, &task)
}

fn suspend(home: &mut Coordinator, mut run: Run, detail: String) -> Result<(), ReplicaError> {
    orbist_trace::event!("run.suspended","task":run.task);
    work::expire_session(&mut Journal(home), &TaskId(run.task.clone()))?;
    run.state = RunState::WaitingOnUser;
    run.detail = detail;
    save(home, &run)?;
    super::approvals::forget_approvals(home, &run.task)
}

pub fn settle_run(
    home: &mut Coordinator,
    setup: Setup<'_>,
    task: &str,
    outcome: Result<Turn, DriveError>,
) -> Result<(), ReplicaError> {
    let Some(run) = run_of(home, task)? else {
        return Ok(());
    };
    note_fast_failure(home, &run, &outcome)?;
    if let Err(DriveError::Io(error)) = &outcome {
        let timeout = error.kind() == std::io::ErrorKind::TimedOut;
        if timeout || error.to_string().starts_with("Context ceiling reached") {
            return interrupt(home, setup, run, error.to_string(), timeout);
        }
    }
    if let Err(DriveError::CutOff(signal)) = &outcome
        && settle_cut_off(home, setup, task, &run, signal)?
    {
        return Ok(());
    }
    release(home, setup, task)?;
    let turn = match outcome {
        Ok(turn) => turn,
        Err(reason) => return settle_failed(home, run, task, &reason),
    };
    super::approvals::forget_approvals(home, task)?;
    note_session(home, task, &turn.session)?;
    if turn.tokens > 0 {
        let charge = format!("{task}/{}", run.started);
        execution::spend(&mut Journal(home), &run.account, &charge, turn.tokens)?;
    }
    let ended = now();
    let duration_ms = ended.saturating_sub(run.started).saturating_mul(1000);
    let reply = scrubbed(&turn.reply);
    let observed = Observed {
        message: reply.clone(),
        tokens: turn.tokens,
        duration_ms,
        calls: Vec::new(),
    };
    let done = Run {
        state: RunState::Done,
        detail: reply,
        ended,
        ..run
    };
    let mut changes = vec![
        super::records::turn_change(home, task, &observed)?,
        journal::delete(super::fleet::pending_prompt(task)),
        journal::delete(format!("limit-notice/{task}")),
        journal::put(format!("{RUNS}{task}"), &done)?,
    ];
    changes.extend(super::fleet::local_result(home, &done)?);
    changes.extend(execution::finish_change(&Journal(home), task)?);
    commit(home, &changes)?;
    finish_checkpoint(home, &done, &turn.session)?;
    publish_living_spec_outcome(home, task, &done.detail)?;
    advance_task_plans(home, task)?;
    orbist_trace::event!("recovery.attempt_finished", "task": task);
    orbist_trace::event!(
        "chat.assistant",
        "task": task,
        "session": turn.session,
        "text": done.detail,
        "tokens": turn.tokens,
    );
    orbist_trace::event!(
        "run.done",
        "task": task,
        "account": done.account,
        "provider": done.provider,
        "session": turn.session,
        "tokens": turn.tokens,
        "duration_s": done.ended.saturating_sub(done.started),
    );
    Ok(())
}

fn settle_cut_off(
    home: &mut Coordinator,
    setup: Setup<'_>,
    task: &str,
    run: &Run,
    signal: &execution::CutOff,
) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Called from settle_run to record a pool cut-off hold");
    if run.state != RunState::Working
        || execution::assignment(&Journal(home), task)?
            .is_none_or(|a| a.account.as_ref() != Some(&run.account) || a.cut_off)
    {
        return Ok(true);
    }
    if execution::tracked_attempt(&Journal(home), task)?.is_some_and(|a| {
        a.effective_state(RecoveryState::Interrupted) == RecoveryState::Interrupted
    }) {
        pool_logins(home, &run.provider)?;
        let at = now();
        let _captured = checkpoints::capture_run(home, run, at.saturating_mul(1000));
        execution::record_cut_off(&mut Journal(home), task, at, Some(signal), |assignment| {
            let offer = assignment.offers.first().or(assignment.blocked.as_ref());
            let detail =
                offer.map_or_else(|| signal.to_string(), |offer| format!("{signal}. {offer}"));
            let held = Run {
                state: RunState::WaitingOnUser,
                detail,
                ..run.clone()
            };
            journal::put(format!("{RUNS}{task}"), &held).map(Some)
        })?;
        release(home, setup, task)?;
        resume_pools(home, at)?;
        return Ok(true);
    }
    Ok(false)
}

fn record_failure_context(home: &mut Coordinator, task: &str, summary: &str, reproducible: bool) {
    orbist_trace::skip!("Called from settle_run which records the run refusal");
    if let Ok(Some(task_record)) = task_of(home, task)
        && let NavigationTarget::Project(project) = task_record.target
    {
        work::remember(home, project, &task_record.input, "failed").ok();
        work::note_failure(home, project, summary, task, reproducible).ok();
    }
}

fn publish_living_spec_outcome(
    home: &mut Coordinator,
    task: &str,
    detail: &str,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Called from settle_run which records run.done");
    if let Ok(Some(task_record)) = task_of(home, task)
        && let NavigationTarget::Project(project) = task_record.target
        && work::maintenance(home, project)?
        && let Ok(spec_root) = work::spec_folder(home, project)
        && spec_root.is_dir()
    {
        let has_spec = work::spec_location(home, project)?.is_some()
            || work::project_layout(home, project, &spec_root)?
                .spec
                .is_file()
            || !work::evidence(home, &task_record.id)?.is_empty();
        if has_spec {
            let note = if detail.is_empty() {
                task_record.input
            } else {
                format!("{}: {detail}", task_record.input)
            };
            if let Err(error) = work::publish_project_outcome(
                home,
                project,
                &spec_root,
                &format!("task-{task}"),
                &note,
            ) {
                orbist_trace::err!("cannot publish living spec outcome: {error}");
            }
        }
    }
    Ok(())
}

#[test]
fn verified_reference_selects_the_pi_login_for_auto_tasks() -> Result<(), Box<dyn std::error::Error>>
{
    use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
    orbist_trace::skip!("Exercise revision verification and the actual task login decision");
    let folder = tempfile::tempdir()?;
    let store = orbist_store::Store::open(&folder.path().join("home.redb"))?;
    let node = NodeKey("desk".into());
    let identity = PeerIdentity {
        node_key: node.clone(),
        tailnet_id: TailnetId("network".into()),
        device_name: "desk".into(),
    };
    let mut home = Coordinator::restore(identity, ([100, 64, 0, 1], 4100).into(), store)?;
    let task = work::Task {
        id: TaskId("test".into()),
        target: NavigationTarget::Global,
        input: String::new(),
        workspace: "default".into(),
    };
    let edit = home.edit_device(&node, SettingKey::Reference, SettingValue::Kimi, 0)?;
    home.settle_local_settings(edit.desired, Some("Install failed".into()))?;
    let failed = home.device_settings(&node)?;
    assert!(failed.failed && failed.pending());
    assert_eq!(task_login(&mut home, &task)?, "Auto");
    super::install_revision(folder.path(), edit.desired, &edit.values)?;
    home.settle_local_settings(edit.desired, None)?;
    assert_eq!(
        task_login(&mut home, &task)?,
        format!("Pinned:{}", execution::pi_reference("Kimi Code"))
    );
    Ok(())
}
