use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use orbist_domain::{projects::NavigationTarget, tasks::TaskId};
use orbist_fleet::{Coordinator, ReplicaError};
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

const RUNS: &str = "desktop/run/";
const MAX_RUNS: usize = 4;
const CONTINUE: &str =
    "Continue the task where you stopped. Do not repeat work that is already done.";
const NATIVE: [(Harness, &str); 3] = [
    (Harness::Claude, "claude"),
    (Harness::Codex, "codex"),
    (Harness::Antigravity, "antigravity"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunState {
    Waiting,
    Working,
    Done,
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
    fn waiting(task: &str) -> Self {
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

    fn installed(&self) -> Vec<Harness> {
        execution::discover(self.programs)
            .into_iter()
            .map(|installed| installed.harness)
            .collect()
    }
}

pub struct Order {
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

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn save(home: &mut Coordinator, run: &Run) -> Result<(), ReplicaError> {
    let change = journal::put(format!("{RUNS}{}", run.task), run)?;
    commit(home, &[change])
}

pub fn runs(home: &Coordinator) -> Result<Vec<Run>, ReplicaError> {
    journal::list(home, RUNS)
}

pub(super) fn run_of(home: &Coordinator, task: &str) -> Result<Option<Run>, ReplicaError> {
    journal::get(home, &format!("{RUNS}{task}"))
}

pub fn queue_run(home: &mut Coordinator, task: &str) -> Result<(), ReplicaError> {
    requeue(home, task, None)
}

fn requeue(
    home: &mut Coordinator,
    task: &str,
    source: Option<checkpoints::Restart>,
) -> Result<(), ReplicaError> {
    let key = checkpoints::restart_key(task);
    let restart_pending = source.is_some();
    let restart = match source {
        Some(source) => journal::put(key, &source)?,
        None => journal::delete(key),
    };
    commit(
        home,
        &[
            journal::put(format!("{RUNS}{task}"), &Run::waiting(task))?,
            restart,
        ],
    )?;
    orbist_trace::event!("run.queued", "task": task, "restart": restart_pending);
    Ok(())
}

pub fn recover_runs(home: &mut Coordinator, setup: Setup<'_>) -> Result<(), ReplicaError> {
    execution::record_start(&mut Journal(home), "desktop")?;
    register_logins(home, &setup.installed())?;
    let cut: Vec<Run> = runs(home)?
        .into_iter()
        .filter(|run| run.state == RunState::Working)
        .collect();
    for run in cut {
        execution::dispatch_recovery(&mut Journal(home), &run.task)?;
        release(home, setup, &run.task)?;
        let source = checkpoints::restart_source(home, &run)?;
        let has_checkpoint = source.is_some();
        requeue(home, &run.task, source)?;
        orbist_trace::event!(
            "run.recovered",
            "task": run.task,
            "account": run.account,
            "provider": run.provider,
            "has_checkpoint": has_checkpoint,
        );
    }
    Ok(())
}

fn release(home: &mut Coordinator, setup: Setup<'_>, task: &str) -> Result<(), ReplicaError> {
    match execution::finish_agent(&mut Journal(home), &setup.logins(), task) {
        Err(AgentError::Journal(error)) => Err(error),
        _ => Ok(()),
    }
}

fn register_logins(home: &mut Coordinator, installed: &[Harness]) -> Result<(), ReplicaError> {
    let held = accounts(home)?;
    for (harness, provider) in NATIVE {
        let managed: Vec<_> = held
            .iter()
            .filter(|account| account.sign_in.harness == harness && !account.paused)
            .collect();
        for account in &managed {
            remember(home, &account.sign_in.identity, provider)?;
        }
        if harness == Harness::Antigravity || !installed.contains(&harness) {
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
        return Ok(());
    }
    let login = execution::resolve_mode(&Journal(home), mode)?;
    let session = execution::AgentSession {
        account: login.account,
        mode: mode.to_owned(),
        ..execution::AgentSession::default()
    };
    execution::keep_session(&mut Journal(home), agent, &session)?;
    orbist_trace::event!("login.selected", "agent": agent, "mode": mode, "switched": false);
    Ok(())
}

fn workspace(
    home: &mut Coordinator,
    setup: Setup<'_>,
    task: &work::Task,
) -> Result<Result<PathBuf, String>, ReplicaError> {
    let copies = setup.data.join("copies");
    let folder = match task.target {
        NavigationTarget::Global => None,
        NavigationTarget::Project(id) => projects(home)?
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
    let targets = std::iter::once(NavigationTarget::Global).chain(
        projects(home)?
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

fn refuse(home: &mut Coordinator, run: Run, reason: &str) -> Result<(), ReplicaError> {
    let detail = scrubbed(reason);
    let ended = now();
    let duration_s = if run.started > 0 {
        ended.saturating_sub(run.started)
    } else {
        0
    };
    let failed = Run {
        state: RunState::Failed,
        detail,
        ended,
        ..run
    };
    save(home, &failed)?;
    orbist_trace::event!(
        "run.failed",
        "task": failed.task,
        "account": failed.account,
        "provider": failed.provider,
        "reason": failed.detail,
        "duration_s": duration_s,
    );
    Ok(())
}

pub(super) fn scrubbed(text: &str) -> String {
    Scrubber::new(Vec::new())
        .ok()
        .and_then(|scrubber| scrubber.text(text).value().as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub fn prepare_runs(home: &mut Coordinator, setup: Setup<'_>) -> Result<Vec<Order>, ReplicaError> {
    let waiting: Vec<Run> = runs(home)?
        .into_iter()
        .filter(|run| run.state == RunState::Waiting)
        .collect();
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
    let mut orders = Vec::new();
    for run in waiting {
        if let Some(order) = prepare(home, setup, &installed, run)? {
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
    let config = &snapshot.effective;
    if !config.skills && !config.terse {
        return None;
    }
    let bank = config
        .skills
        .then(|| execution::system1::bank(setup.data, &snapshot.scope))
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

fn trace_started(run: &Run, harness: Harness, mode: &str, resumed: bool, has_instructions: bool) {
    orbist_trace::event!(
        "run.started",
        "task": run.task,
        "account": run.account,
        "provider": run.provider,
        "harness": format!("{harness:?}"),
        "mode": mode,
        "resumed": resumed,
        "has_instructions": has_instructions,
    );
}

fn prepare(
    home: &mut Coordinator,
    setup: Setup<'_>,
    installed: &[execution::Installed],
    run: Run,
) -> Result<Option<Order>, ReplicaError> {
    let busy: Vec<Run> = runs(home)?
        .into_iter()
        .filter(|other| other.state == RunState::Working)
        .collect();
    if busy.len() >= MAX_RUNS {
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
    let mate = task.target.conversation().0;
    let mode = login_mode(home, &mate)?;
    let chosen = mode.strip_prefix("Pinned:").unwrap_or(&mode);
    let launched = execution::launch_agent(&mut Journal(home), &setup.logins(), &run.task, chosen);
    let launch = match launched {
        Ok(launch) => launch,
        Err(AgentError::Queued) => return Ok(None),
        Err(AgentError::Journal(error)) => return Err(error),
        Err(error) => return refuse(home, run, &error.to_string()).map(|()| None),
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
    let native = driver.and_then(|_| native_launch(harness, &setup.logins().join(&launch.account)));
    let Some(mut native) = native else {
        release(home, setup, &run.task)?;
        let reason = format!("{} is not installed on this computer", run.provider);
        return refuse(home, run, &reason).map(|()| None);
    };
    if launch.account.starts_with("system-") {
        native.environment.clear();
    }
    if let Some(path) = setup.programs.search_path().to_str() {
        native.environment.push(("PATH", path.to_owned()));
    }
    let mut instructions = launch.instructions;
    let scope = system1_scope(home, &task);
    let snapshot = execution::system1::read(&Journal(home), &scope).ok();
    let system1 = managed_config(snapshot.as_ref(), driver);
    let delivery = snapshot
        .as_ref()
        .and_then(|s| append_context(home, setup, &task, &run, s, &mut instructions));
    if let Some(instructions) = &instructions {
        native = native.instructed(harness, instructions);
    }
    let resume = execution::agent_session(&Journal(home), &run.task)?
        .filter(|held| held.account == run.account)
        .and_then(|held| held.confirmed.filter(|known| *known == held.session));
    if let Some(session) = &resume {
        native = native.resuming(harness, session);
        if system1.compress && harness == Harness::Claude {
            native.with_system1_session(session);
        }
    }
    let resumed = resume.is_some();
    execution::start_attempt(&mut Journal(home), &run.task)?;
    let started = Run {
        state: RunState::Working,
        started: now(),
        ..run
    };
    save(home, &started)?;
    trace_started(&started, harness, &mode, resumed, instructions.is_some());
    Ok(Some(Order {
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
        prompt: if resumed {
            CONTINUE.to_owned()
        } else {
            task.input
        },
        stop: Arc::default(),
    }))
}

pub fn drive(order: &Order, client: &dyn Client) -> Result<Turn, DriveError> {
    let started = Instant::now();
    orbist_trace::event!(
        "driver.start",
        "task": order.task,
        "harness": format!("{:?}", order.harness),
        "resumed": order.resume.is_some(),
    );
    let outcome = (|| {
        let mut process = Process::spawn(&order.launch, &order.programs, &order.directory)?;
        process.stop_on(order.stop_switch());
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
            "harness": format!("{:?}", order.harness),
            "session": turn.session,
            "tokens": turn.tokens,
            "elapsed_ms": elapsed_ms,
        ),
        Err(error) => orbist_trace::event!(
            "driver.error",
            "task": order.task,
            "harness": format!("{:?}", order.harness),
            "error": error.to_string(),
            "stopped": order.stop.load(Ordering::SeqCst),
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
    held.account = run.account;
    session.clone_into(&mut held.session);
    held.confirmed = Some(session.to_owned());
    execution::keep_session(&mut Journal(home), task, &held)?;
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
        calls: Vec::new(),
    };
    record_turn(home, task, &observed)?;
    orbist_trace::event!(
        "chat.assistant",
        "task": task,
        "session": "",
        "kind": "report",
        "text": observed.message,
    );
    Ok(())
}

pub fn settle_run(
    home: &mut Coordinator,
    setup: Setup<'_>,
    task: &str,
    outcome: Result<Turn, String>,
) -> Result<(), ReplicaError> {
    let Some(run) = run_of(home, task)? else {
        return Ok(());
    };
    release(home, setup, task)?;
    super::approvals::forget_approvals(home, task)?;
    let turn = match outcome {
        Ok(turn) => turn,
        Err(reason) => {
            forget_session(home, task)?;
            return refuse(home, run, &reason);
        }
    };
    execution::finish_attempt(&mut Journal(home), task)?;
    note_session(home, task, &turn.session)?;
    if turn.tokens > 0 {
        let charge = format!("{task}/{}", run.started);
        execution::spend(&mut Journal(home), &run.account, &charge, turn.tokens)?;
    }
    let reply = scrubbed(&turn.reply);
    let observed = Observed {
        message: reply.clone(),
        tokens: turn.tokens,
        calls: Vec::new(),
    };
    record_turn(home, task, &observed)?;
    let ended = now();
    let duration_s = if run.started > 0 {
        ended.saturating_sub(run.started)
    } else {
        0
    };
    orbist_trace::event!(
        "chat.assistant",
        "task": task,
        "session": turn.session,
        "text": reply,
        "tokens": turn.tokens,
    );
    let done = Run {
        state: RunState::Done,
        detail: reply,
        ended,
        ..run
    };
    save(home, &done)?;
    orbist_trace::event!(
        "run.done",
        "task": task,
        "account": done.account,
        "provider": done.provider,
        "session": turn.session,
        "tokens": turn.tokens,
        "duration_s": duration_s,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use orbist_domain::{projects::NavigationTarget, tasks::TaskId};
    use orbist_fleet::Coordinator;
    use orbist_protocol::{Capture, Command, NodeKey, PeerIdentity, RequestId, TailnetId};
    use orbist_store::Store;
    use serde_json::Value;

    use super::*;

    fn drain(rx: &mut tokio::sync::broadcast::Receiver<Value>) -> Vec<Value> {
        let mut out = Vec::new();
        while let Ok(value) = rx.try_recv() {
            out.push(value);
        }
        out
    }

    #[test]
    fn traces_chat_run_lifecycle_steering_and_delegation() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let identity = PeerIdentity {
            node_key: NodeKey("local".to_owned()),
            tailnet_id: TailnetId("local".to_owned()),
            device_name: "desk".to_owned(),
        };
        let store = Store::open(&dir.path().join("orbist.redb"))?;
        let mut home = Coordinator::start(identity.clone(), store)?;
        let mut rx = orbist_trace::subscribe();

        let draft = Command::SaveDraft {
            target: NavigationTarget::Global,
            text: "unsubmitted secret draft".to_owned(),
        };
        work::submit(&mut home, "owner", &draft)?;
        assert!(drain(&mut rx).is_empty());

        let typed = Command::Ask {
            request: RequestId("req-1".to_owned()),
            target: NavigationTarget::Global,
            capture: Capture::Typed("hello with sk-proj-secretvalue".to_owned()),
        };
        let receipt =
            work::submit(&mut home, "owner", &typed)?.ok_or("missing receipt for typed ask")?;
        let spoken = Command::Ask {
            request: RequestId("req-2".to_owned()),
            target: NavigationTarget::Global,
            capture: Capture::Spoken("spoken hello".to_owned()),
        };
        work::submit(&mut home, "owner", &spoken)?;

        queue_run(&mut home, &receipt.task.0)?;
        let setup = Setup {
            data: dir.path(),
            programs: &Programs::none(),
        };
        settle_run(
            &mut home,
            setup,
            &receipt.task.0,
            Ok(Turn {
                session: "sess-1".to_owned(),
                reply: "all done".to_owned(),
                tokens: 42,
            }),
        )?;

        work::start_task(&mut home, &TaskId("t99".to_owned()), &identity.node_key)?;
        work::steer(&mut home, &identity, &receipt.task, 0, "adjust plan")?;

        let events = drain(&mut rx);
        let chat_users: Vec<&Value> = events
            .iter()
            .filter(|e| e["event"] == "chat.user")
            .collect();
        assert_eq!(chat_users.len(), 2);
        assert_eq!(chat_users[0]["fields"]["kind"], "typed");
        assert_eq!(chat_users[0]["fields"]["task"], receipt.task.0);
        assert_eq!(chat_users[0]["fields"]["conversation"], "global");
        assert!(
            !chat_users[0]["fields"]["text"]
                .to_string()
                .contains("secretvalue")
        );
        assert_eq!(chat_users[1]["fields"]["kind"], "spoken");
        assert_eq!(chat_users[1]["fields"]["text"], "spoken hello");

        let assistant = events
            .iter()
            .find(|e| e["event"] == "chat.assistant")
            .ok_or("missing chat.assistant event")?;
        assert_eq!(assistant["fields"]["task"], receipt.task.0);
        assert_eq!(assistant["fields"]["session"], "sess-1");
        assert_eq!(assistant["fields"]["text"], "all done");
        assert_eq!(assistant["fields"]["tokens"], 42);

        assert!(events.iter().any(|e| e["event"] == "run.queued"));
        assert!(events.iter().any(|e| e["event"] == "run.done"));
        assert!(events.iter().any(|e| e["event"] == "quota.spend"));
        assert!(events.iter().any(|e| e["event"] == "task.delegated"));
        assert!(events.iter().any(|e| e["event"] == "steering.sent"));
        Ok(())
    }
}
