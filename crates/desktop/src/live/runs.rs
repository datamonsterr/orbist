use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use orbist_engine::desktop::{self, Approval, Ruled, Run, RunState, Setup};
use orbist_engine::execution::{self, Ask, Client, Programs, Turn};

use super::Home;
use crate::model::{CrewState, Crewmate, Event, Provider};

enum Report {
    Session(String, String),
    Ask(String, Ask, Sender<bool>),
    Done(String, Result<Turn, String>),
}

struct Reporter {
    task: String,
    sender: Sender<Report>,
}

impl Client for Reporter {
    fn started(&self, session: &str) {
        drop(
            self.sender
                .send(Report::Session(self.task.clone(), session.to_owned())),
        );
    }

    fn allow(&self, ask: &Ask) -> bool {
        let (answer, decided) = channel();
        let asked = Report::Ask(self.task.clone(), ask.clone(), answer);
        self.sender.send(asked).is_ok() && decided.recv().unwrap_or(false)
    }
}

pub(super) struct Host {
    data: PathBuf,
    programs: Programs,
    sender: Sender<Report>,
    reports: Receiver<Report>,
    pending: RefCell<Vec<(Approval, Sender<bool>)>>,
}

impl Host {
    pub(super) fn new(data: &Path, programs: Programs) -> Self {
        let (sender, reports) = channel();
        Self {
            data: data.to_owned(),
            programs,
            sender,
            reports,
            pending: RefCell::default(),
        }
    }

    pub(super) fn setup(&self) -> Setup<'_> {
        Setup {
            data: &self.data,
            programs: &self.programs,
        }
    }
}

impl Home {
    pub(super) fn start(&self, task: &str) -> bool {
        if let Err(error) = desktop::queue_run(&mut self.coordinator(), task) {
            eprintln!("Cannot queue the run: {error}");
        } else {
            self.pump();
        }
        true
    }

    pub(super) fn pump(&self) -> bool {
        let mut changed = false;
        while let Ok(report) = self.host.reports.try_recv() {
            self.take(report);
            changed = true;
        }
        let orders = desktop::prepare_runs(&mut self.coordinator(), self.host.setup())
            .unwrap_or_else(|error| {
                eprintln!("Cannot start the runs: {error}");
                Vec::new()
            });
        for order in orders {
            let reporter = Reporter {
                task: order.task.clone(),
                sender: self.host.sender.clone(),
            };
            thread::spawn(move || {
                let outcome = desktop::drive(&order, &reporter).map_err(|error| error.to_string());
                drop(
                    reporter
                        .sender
                        .send(Report::Done(reporter.task.clone(), outcome)),
                );
            });
            changed = true;
        }
        changed
    }

    fn take(&self, report: Report) {
        let recorded = match report {
            Report::Session(task, session) => {
                desktop::note_session(&mut self.coordinator(), &task, &session)
            }
            Report::Ask(task, ask, answer) => {
                let ruled = desktop::request_approval(&mut self.coordinator(), &task, &ask);
                match ruled {
                    Ok(Ruled::Waiting(approval)) => {
                        self.host.pending.borrow_mut().push((*approval, answer));
                        Ok(())
                    }
                    Ok(ruled) => {
                        answer.send(matches!(ruled, Ruled::Allowed)).ok();
                        Ok(())
                    }
                    Err(error) => Err(error),
                }
            }
            Report::Done(task, outcome) => {
                self.host
                    .pending
                    .borrow_mut()
                    .retain(|(approval, _)| approval.task != task);
                let setup = self.host.setup();
                desktop::settle_run(&mut self.coordinator(), setup, &task, outcome)
            }
        };
        if let Err(error) = recorded {
            eprintln!("Cannot record the run: {error}");
        }
    }

    pub(super) fn approval(&self, task: &str) -> Option<Approval> {
        let pending = self.host.pending.borrow();
        let found = pending.iter().find(|(approval, _)| approval.task == task);
        found.map(|(approval, _)| approval.clone())
    }

    pub(super) fn decide_approval(&self, id: &str, allow: bool) -> Result<(), String> {
        let (approval, answer) = {
            let mut pending = self.host.pending.borrow_mut();
            let position = pending
                .iter()
                .position(|(approval, _)| approval.id == id)
                .ok_or_else(|| tr!("Nothing waits on this answer").to_owned())?;
            pending.remove(position)
        };
        let allowed = desktop::decide_approval(&mut self.coordinator(), &approval, allow)
            .map_err(|error| error.to_string())?;
        answer.send(allowed).ok();
        Ok(())
    }

    pub(super) fn tool_budget(&self, key: &str) -> Option<(usize, usize, bool)> {
        let mut home = self.coordinator();
        desktop::runs(&home)
            .ok()?
            .iter()
            .find(|run| run.task == key)?;
        let journal = desktop::Journal(&mut home);
        let toolset = execution::toolset(&journal, key).ok()?;
        let held = execution::held_agents(&journal)
            .ok()?
            .iter()
            .any(|agent| agent == key);
        Some((toolset.tools.len(), toolset.limit, held))
    }
}

pub(super) fn state_of(asking: bool, finished: bool, run: Option<&Run>) -> CrewState {
    if asking {
        return CrewState::Asking;
    }
    if finished {
        return CrewState::Landed;
    }
    match run.map(|run| run.state) {
        Some(RunState::Working) => CrewState::Working,
        Some(RunState::Done) => CrewState::Landed,
        Some(RunState::Failed) => CrewState::Failed,
        Some(RunState::Waiting) | None => CrewState::Queued,
    }
}

pub(super) fn note_of(state: CrewState, run: Option<&Run>) -> String {
    match (state, run) {
        (CrewState::Landed | CrewState::Failed, Some(run)) => run.detail.clone(),
        (CrewState::Working, _) => tr!("Working").to_owned(),
        _ => tr!("Waiting for a computer to run it").to_owned(),
    }
}

pub(super) fn provider_of(run: &Run) -> Provider {
    match run.provider.as_str() {
        "codex" => Provider::Codex,
        "antigravity" => Provider::Antigravity,
        _ => Provider::Claude,
    }
}

pub(super) fn event_of(crew: &Crewmate, run: &Run) -> Option<Event> {
    let text = match crew.state {
        CrewState::Working => tr!("started"),
        CrewState::Landed => tr!("landed, ready to review"),
        CrewState::Failed => tr!("failed"),
        CrewState::Queued | CrewState::Asking => return None,
    };
    let since = if run.ended == 0 {
        run.started
    } else {
        run.ended
    };
    Some(Event {
        key: crew.key.clone(),
        text: text.to_owned(),
        age: age(seconds().saturating_sub(since)),
        state: crew.state,
    })
}

fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn age(seconds: u64) -> String {
    match seconds {
        0..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

pub(super) fn elapsed_of(run: &Run) -> String {
    if run.started == 0 {
        return String::new();
    }
    let until = if run.ended == 0 { seconds() } else { run.ended };
    age(until.saturating_sub(run.started))
}
