use std::{
    collections::HashMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use orbist_domain::projects::NavigationTarget;
use orbist_engine::{
    desktop::{self, Approval, Journal, Run, RunState},
    execution,
    work::{self, NoticeState},
};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{
    ApprovalView, CardKind, CardView, CrewStatus, CrewView, DecisionView, LocalView, LoginView,
    MachineView, MateView, NoticeView, PlanStepState, RecoveryView, RunView, TurnView,
};

pub(crate) const PRINCIPAL: &str = "local";
pub(crate) const EARLIER_PRINCIPAL: &str = "captain";
const GLOBAL_NAME: &str = "Global";

const fn status(state: RunState) -> CrewStatus {
    orbist_trace::skip!("Builds the status view and records nothing");
    match state {
        RunState::Waiting => CrewStatus::Queued,
        RunState::Working => CrewStatus::Working,
        RunState::WaitingOnUser => CrewStatus::Asking,
        RunState::Done => CrewStatus::Landed,
        RunState::Failed => CrewStatus::Failed,
    }
}

struct Snapshot {
    runs: Vec<Run>,
    approvals: Vec<Approval>,
    finished: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Recovery(HashMap<String, (RunState, Instant, Option<RecoveryView>)>);

impl Recovery {
    pub(crate) fn invalidate_active(&mut self) {
        self.0
            .retain(|_, (state, _, _)| *state != RunState::Working);
    }

    fn sample(&mut self, home: &mut Coordinator, run: &Run) -> Option<RecoveryView> {
        if let Some((state, sampled, recovery)) = self.0.get(&run.task)
            && *state == run.state
            && (*state != RunState::Working || sampled.elapsed() < Duration::from_secs(1))
        {
            return recovery.clone();
        }
        let recovery = desktop::recovery_summary(home, run, millis()).ok();
        self.0.insert(
            run.task.clone(),
            (run.state, Instant::now(), recovery.clone()),
        );
        recovery
    }
}

pub(crate) fn read(home: &mut Coordinator) -> Result<LocalView, ReplicaError> {
    read_with(home, None, None)
}

pub(crate) fn read_with(
    home: &mut Coordinator,
    mut recovery: Option<&mut Recovery>,
    cloud: Option<&crate::service::cloud::Runtime>,
) -> Result<LocalView, ReplicaError> {
    orbist_trace::skip!(
        "read_with is a storage helper and its caller records the resulting transition"
    );
    let snapshot = Snapshot {
        runs: desktop::runs(home)?,
        approvals: desktop::pending_approvals(home)?,
        finished: work::finished_tasks(home)?,
    };
    let mut view = LocalView {
        fleet: desktop::fleet::view(home, millis())?,
        cloud: cloud.and_then(|c| c.read(home).ok()).map(Box::new),
        selected: work::selected(home, PRINCIPAL)?.unwrap_or(NavigationTarget::Global),
        mates: Vec::new(),
        cards: desktop::summaries(home)?,
        notices: Vec::new(),
        runs: Vec::new(),
        approvals: snapshot
            .approvals
            .iter()
            .map(|approval| ApprovalView {
                id: approval.id.clone(),
                task: approval.task.clone(),
                summary: approval.summary.clone(),
                risk: (!approval.risk.is_empty()).then(|| approval.risk.clone()),
                command: (!approval.command.is_empty()).then(|| approval.command.clone()),
            })
            .collect(),
        turns: Vec::new(),
        decisions: desktop::decisions(home)?
            .into_iter()
            .map(|decision| DecisionView {
                card: decision.card,
                update: decision.update,
                answer: decision.answer,
            })
            .collect(),
        logins: logins(home)?,
        machines: execution::discoveries(home)?
            .into_iter()
            .map(|(name, found)| MachineView {
                name,
                drivers: execution::reports(&found)
                    .into_iter()
                    .map(|report| format!("{} {}", report.command, report.version))
                    .collect(),
            })
            .collect(),
        sign_ins: Vec::new(),
        forge_sign_ins: Vec::new(),
        forge: None,
        pinned_notes: desktop::pinned_notes(home)?,
    };
    for approval in snapshot.approvals.iter().filter(|a| a.task == "mcp-proxy") {
        let mut lead = desktop::scrubbed(&approval.summary);
        if !approval.current(home) {
            lead.push_str(
                " · Command revision changed. Always is unavailable. Request a new launch.",
            );
        }
        view.cards.push(CardView {
            id: approval.id.clone(),
            task: approval.task.clone(),
            kind: CardKind::Approval,
            lead,
            update: approval.id.clone(),
            risk: Some(approval.risk.clone()),
            command: Some(approval.command.clone()),
        });
    }
    let projects = desktop::projects(home)?;
    mate(
        home,
        &snapshot,
        NavigationTarget::Global,
        GLOBAL_NAME,
        &mut view,
    )?;
    for project in projects {
        let target = NavigationTarget::Project(project.id);
        mate(home, &snapshot, target, &project.settings.name, &mut view)?;
    }
    for run in &snapshot.runs {
        let metrics = recovery
            .as_deref_mut()
            .and_then(|cache| cache.sample(home, run));
        view.runs.push(run_view(home, run, metrics));
        for turn in desktop::turns(home, &run.task)? {
            view.turns.push(TurnView {
                task: run.task.clone(),
                message: turn.message,
                tokens: turn.tokens,
            });
        }
    }
    for card in &mut view.cards {
        card.lead = desktop::scrubbed(&card.lead);
        card.update = desktop::scrubbed(&card.update);
    }
    Ok(view)
}

pub(crate) fn steer_target(home: &Coordinator, run: &Run) -> Option<String> {
    orbist_trace::skip!("Read-only binding for the active task and model generation");
    if run.state != RunState::Working || run.started == 0 || run.ended != 0 {
        return None;
    }
    let task = orbist_domain::tasks::TaskId(run.task.clone());
    let generation = work::generation(home, &task).ok()?;
    Some(format!("{}:{}:{generation}", run.task, run.started))
}

fn run_view(home: &mut Coordinator, run: &Run, recovery: Option<RecoveryView>) -> RunView {
    orbist_trace::skip!("Project inbox receipt and run status on each refresh");
    let steer_target = steer_target(home, run);
    let steer_delivered = steer_target.as_ref().is_some_and(|target| {
        home.lookup(
            orbist_store::Scope::Engine,
            &format!("steer-delivered/{target}"),
        )
        .ok()
        .flatten()
        .is_some()
    });
    let journal = Journal(home);
    let toolset = execution::toolset(&journal, &run.task).ok();
    let held = execution::held_agents(&journal)
        .unwrap_or_default()
        .contains(&run.task);
    RunView {
        steer_target,
        steer_delivered,
        task: run.task.clone(),
        status: status(run.state),
        detail: run.detail.clone(),
        account: run.account.clone(),
        provider: run.provider.clone(),
        started: run.started,
        ended: run.ended,
        tools: toolset.as_ref().map_or(0, |set| set.tools.len()),
        tool_limit: toolset.as_ref().map_or(0, |set| set.limit),
        tools_held: held,
        recovery,
        directory: (!run.directory.as_os_str().is_empty())
            .then(|| run.directory.to_string_lossy().into_owned()),
    }
}

fn crew_status(asking: bool, finished: bool, run: Option<&Run>, blocked: bool) -> CrewStatus {
    orbist_trace::skip!("Pure status derivation for a task row");
    if asking {
        CrewStatus::Asking
    } else if finished {
        CrewStatus::Landed
    } else if let Some(run) = run {
        if run.state == RunState::Waiting && blocked {
            CrewStatus::Blocked
        } else {
            status(run.state)
        }
    } else if blocked {
        CrewStatus::Blocked
    } else {
        CrewStatus::Queued
    }
}

struct ProjectedPlan {
    dependencies: Vec<String>,
    ready: bool,
    tags: Vec<String>,
    backlogged: bool,
    steps: Vec<orbist_protocol::PlanStepView>,
}

fn plan_fields(
    plan_info: Option<work::TaskPlanInfo>,
    status: CrewStatus,
    runs: &[Run],
) -> ProjectedPlan {
    orbist_trace::skip!("Pure projection of task plan metadata into view fields");
    let (dependencies, ready, tags, backlogged, mut steps) = match plan_info {
        Some(info) => (
            info.dependencies,
            info.ready,
            info.tags,
            info.backlogged,
            info.steps,
        ),
        None => (
            Vec::new(),
            status == CrewStatus::Queued,
            Vec::new(),
            false,
            Vec::new(),
        ),
    };
    for step in &mut steps {
        if runs
            .iter()
            .any(|active| active.task == step.id && active.state == RunState::Working)
        {
            step.state = PlanStepState::Working;
        }
    }
    ProjectedPlan {
        dependencies,
        ready,
        tags,
        backlogged,
        steps,
    }
}

fn mate(
    home: &mut Coordinator,
    snapshot: &Snapshot,
    target: NavigationTarget,
    name: &str,
    view: &mut LocalView,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Read-only per-mate projection during service refresh");
    let id = target.conversation().0;
    let mut crew = Vec::new();
    for task in work::tasks(home, target)? {
        let key = task.id.0.clone();
        let question = work::blocked(home, &key)?.into_iter().next();
        let approval = snapshot.approvals.iter().find(|found| found.task == key);
        let run = snapshot.runs.iter().find(|run| run.task == key);
        let plan_info = work::task_plan_info(home, &task.id)?;
        let blocked = plan_info.as_ref().is_some_and(|info| info.blocked);
        let status = crew_status(
            question.is_some() || approval.is_some(),
            snapshot.finished.contains(&key),
            run,
            blocked,
        );
        let ProjectedPlan {
            dependencies,
            ready,
            tags,
            backlogged,
            steps,
        } = plan_fields(plan_info, status, &snapshot.runs);
        let mut note = question
            .clone()
            .or_else(|| approval.map(|approval| approval.summary.clone()))
            .or_else(|| run.map(|run| run.detail.clone()))
            .unwrap_or_default();
        if status == CrewStatus::Blocked && note.is_empty() && !dependencies.is_empty() {
            note = format!("Waiting on {}", dependencies.join(", "));
        }
        let copy_path = run
            .filter(|run| !run.directory.as_os_str().is_empty())
            .map(|run| run.directory.to_string_lossy().into_owned());
        let cards = desktop::task_cards(home, &task.id, run)?;
        if let Some(question) = question {
            if work::notice_state(home, &question)? == Some(NoticeState::Open) {
                view.notices.push(NoticeView {
                    id: question.clone(),
                    task: key.clone(),
                    mate: id.clone(),
                });
            }
            view.cards.push(CardView {
                id: key.clone(),
                task: key.clone(),
                kind: CardKind::Question,
                lead: question.clone(),
                update: question,
                risk: None,
                command: None,
            });
        } else if let Some(approval) = approval {
            push_approval_card(view, &id, &key, approval);
        } else if matches!(status, CrewStatus::Landed | CrewStatus::Failed)
            && !cards
                .iter()
                .any(|card| card.id.starts_with("checkpoint/") || card.id.starts_with("effect/"))
        {
            push_outcome_card(view, &id, &key, status, &note);
        }
        view.cards.extend(cards);
        crew.push(CrewView {
            review: work::review_view(home, &task.id)?,
            title: task.input.lines().next().unwrap_or_default().to_owned(),
            task: key,
            status,
            note,
            dependencies,
            ready,
            tags,
            backlogged,
            steps,
            copy_path,
        });
    }
    view.mates.push(MateView {
        login_mode: desktop::login_mode(home, &id)?,
        draft: work::draft(home, target)?,
        history: work::history(home, target)?
            .into_iter()
            .map(|turn| turn.text)
            .collect(),
        id,
        target,
        name: name.to_owned(),
        crew,
    });
    Ok(())
}

fn push_approval_card(view: &mut LocalView, mate: &str, key: &str, approval: &Approval) {
    orbist_trace::skip!("Read-only approval card projection during service refresh");
    view.notices.push(NoticeView {
        id: approval.id.clone(),
        task: key.to_owned(),
        mate: mate.to_owned(),
    });
    view.cards.push(CardView {
        id: approval.id.clone(),
        task: key.to_owned(),
        kind: CardKind::Approval,
        lead: approval.summary.clone(),
        update: approval.id.clone(),
        risk: (!approval.risk.is_empty()).then(|| approval.risk.clone()),
        command: (!approval.command.is_empty()).then(|| approval.command.clone()),
    });
}

fn push_outcome_card(view: &mut LocalView, mate: &str, key: &str, status: CrewStatus, note: &str) {
    orbist_trace::skip!("Read-only outcome card projection during service refresh");
    let update = format!("{key}:{status:?}");
    if status == CrewStatus::Landed
        && !view
            .decisions
            .iter()
            .any(|decision| decision.card == key && decision.update == update)
    {
        view.notices.push(NoticeView {
            id: format!("done/{key}"),
            task: key.to_owned(),
            mate: mate.to_owned(),
        });
    }
    view.cards.push(CardView {
        id: key.to_owned(),
        task: key.to_owned(),
        kind: CardKind::Outcome,
        lead: note.to_owned(),
        update,
        risk: None,
        command: None,
    });
}

fn logins(home: &mut Coordinator) -> Result<Vec<LoginView>, ReplicaError> {
    let mut known: Vec<(String, String, bool)> = desktop::accounts(home)?
        .into_iter()
        .filter(|account| !account.paused)
        .map(|account| {
            let harness = format!("{:?}", account.sign_in.harness).to_lowercase();
            (account.sign_in.identity, harness, false)
        })
        .collect();
    for (harness, system) in desktop::system_logins(home) {
        known.push((system, format!("{harness:?}").to_lowercase(), true));
    }
    let now = millis();
    let journal = Journal(home);
    Ok(known
        .into_iter()
        .map(|(account, harness, system)| {
            let used_percent = execution::standing(&journal, &account, now)
                .ok()
                .and_then(|standing| standing.percent)
                .map(|left| 100_u8.saturating_sub(u8::try_from(left).unwrap_or(100)));
            LoginView {
                account,
                harness,
                system,
                used_percent,
            }
        })
        .collect())
}

pub(crate) fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}
