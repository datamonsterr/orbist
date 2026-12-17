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
    MachineView, MateView, NoticeView, RecoveryView, RunView, TurnView,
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
        cards: Vec::new(),
        notices: Vec::new(),
        runs: Vec::new(),
        approvals: snapshot
            .approvals
            .iter()
            .map(|approval| ApprovalView {
                id: approval.id.clone(),
                task: approval.task.clone(),
                summary: approval.summary.clone(),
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
    };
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
    let ready: HashMap<_, _> = snapshot
        .runs
        .iter()
        .filter(|r| r.state == RunState::Done && r.ended > 0)
        .map(|r| (r.task.as_str(), r.ended))
        .collect();
    view.cards.sort_by_key(|card| {
        if card.kind == CardKind::Outcome {
            ready.get(card.task.as_str()).copied().unwrap_or(u64::MAX)
        } else {
            0
        }
    });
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
    }
}

fn review_age(ended: u64, now: u64) -> (String, bool) {
    orbist_trace::skip!("Pure review clock formatting for both clients");
    let age = now.saturating_sub(ended);
    let threshold = std::env::var("ORBIST_REVIEW_REMINDER_SECONDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(14400);
    (
        format!("Awaiting review · {}h {}m", age / 3600, age % 3600 / 60),
        age >= threshold,
    )
}

fn project_reminder(
    home: &Coordinator,
    view: &mut LocalView,
    run: Option<&Run>,
    finished: bool,
    key: &str,
    id: &str,
    note: &mut String,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Read-only projection of unresolved reminders");
    let mut reminder = None;
    if let Some(run) = run {
        if run.state == RunState::Done && run.ended > 0 && !finished {
            let (age, due) = review_age(run.ended, millis() / 1000);
            *note = format!("{age} · {note}");
            if due {
                reminder = Some(format!("Review {key} · {}", run.ended));
            }
        } else if run.state == RunState::Waiting && run.detail.starts_with("Parent unavailable · ")
        {
            reminder = Some(
                run.detail
                    .split(" · ")
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" · "),
            );
        }
    }
    if let Some(notice) = reminder
        && !view.notices.iter().any(|n| n.id == notice)
        && matches!(
            work::notice_state(home, &notice)?,
            None | Some(NoticeState::Open)
        )
    {
        view.notices.push(NoticeView {
            id: notice,
            task: key.to_owned(),
            mate: id.to_owned(),
        });
    }
    Ok(())
}

fn criteria_note(
    home: &Coordinator,
    task: &work::Task,
    note: String,
) -> Result<String, ReplicaError> {
    orbist_trace::skip!("Read-only private criteria for the task owner");
    let criteria = work::criteria(home, &task.id)?;
    if criteria.is_empty() {
        return Ok(note);
    }
    let label =
        if criteria.len() == 1 && task.input.trim().lines().next() == Some(criteria[0].as_str()) {
            "No automated check"
        } else {
            "Acceptance criteria"
        };
    Ok(format!("{note} · {label} · {}", criteria.join(" · ")))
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
        let status = if question.is_some() || approval.is_some() {
            CrewStatus::Asking
        } else if snapshot.finished.contains(&key) {
            CrewStatus::Landed
        } else {
            run.map_or(CrewStatus::Queued, |run| status(run.state))
        };
        let mut note = question
            .clone()
            .or_else(|| approval.map(|approval| approval.summary.clone()))
            .or_else(|| run.map(|run| run.detail.clone()))
            .unwrap_or_default();
        project_reminder(
            home,
            view,
            run,
            snapshot.finished.contains(&key),
            &key,
            &id,
            &mut note,
        )?;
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
            });
        } else if let Some(approval) = approval {
            view.cards.push(CardView {
                id: approval.id.clone(),
                task: key.clone(),
                kind: CardKind::Approval,
                lead: approval.summary.clone(),
                update: approval.id.clone(),
            });
        } else if matches!(status, CrewStatus::Landed | CrewStatus::Failed)
            && !cards
                .iter()
                .any(|card| card.id.starts_with("checkpoint/") || card.id.starts_with("effect/"))
        {
            view.cards.push(CardView {
                id: key.clone(),
                task: key.clone(),
                kind: CardKind::Outcome,
                lead: note.clone(),
                update: format!("{key}:{status:?}"),
            });
        }
        let note = criteria_note(home, &task, note)?;
        view.cards.extend(cards);
        crew.push(CrewView {
            review: work::review_view(home, &task.id)?,
            title: task.input.lines().next().unwrap_or_default().to_owned(),
            task: key,
            status,
            note,
        });
    }
    crew.sort_by_key(|item| {
        snapshot
            .runs
            .iter()
            .find(|r| r.task == item.task && r.state == RunState::Done && r.ended > 0)
            .map_or(0, |r| r.ended)
    });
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

#[test]
fn review_age_reaches_threshold() {
    assert_eq!(
        review_age(1, 14400),
        ("Awaiting review · 3h 59m".into(), false)
    );
    assert_eq!(
        review_age(1, 14401),
        ("Awaiting review · 4h 0m".into(), true)
    );
}

#[test]
fn reminders_are_deduplicated_and_bound_to_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let (mut home, _service) = crate::service::tests::open(dir.path());
    let mut view = read(&mut home).unwrap();
    let mut run = Run {
        task: "t1".into(),
        state: RunState::Done,
        detail: String::new(),
        provider: String::new(),
        account: String::new(),
        directory: dir.path().to_path_buf(),
        started: 1,
        ended: 2,
    };
    let mut note = String::new();
    for _ in 0..2 {
        project_reminder(
            &home,
            &mut view,
            Some(&run),
            false,
            "t1",
            "global",
            &mut note,
        )
        .unwrap();
    }
    assert_eq!(view.notices.len(), 1);
    let reminder = view.notices.pop().unwrap();
    work::settle_notice(&mut home, &reminder.id, NoticeState::Removed).unwrap();
    project_reminder(
        &home,
        &mut view,
        Some(&run),
        false,
        "t1",
        "global",
        &mut note,
    )
    .unwrap();
    assert_eq!(view.notices, [] as [NoticeView; 0]);
    run.ended = 3;
    project_reminder(
        &home,
        &mut view,
        Some(&run),
        false,
        "t1",
        "global",
        &mut note,
    )
    .unwrap();
    assert_eq!(view.notices.len(), 1);
    view.notices.clear();
    run.state = RunState::Waiting;
    run.detail = "Parent unavailable · parent".into();
    for key in ["t1", "t2", "t3"] {
        project_reminder(
            &home,
            &mut view,
            Some(&run),
            false,
            key,
            "global",
            &mut note,
        )
        .unwrap();
    }
    assert_eq!(view.notices.len(), 1);
}
