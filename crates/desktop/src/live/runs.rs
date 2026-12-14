use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use orbist_engine::desktop::{self, Run, RunState, Setup};
use orbist_engine::execution::{self, Turn};

use super::Home;
use crate::model::{CrewState, Crewmate, Event, Provider};

type Outcome = (String, Result<Turn, String>);

pub(super) struct Host {
    data: PathBuf,
    search_path: OsString,
    sender: Sender<Outcome>,
    finished: Receiver<Outcome>,
}

impl Host {
    pub(super) fn new(data: &Path, search_path: OsString) -> Self {
        let (sender, finished) = channel();
        Self {
            data: data.to_owned(),
            search_path,
            sender,
            finished,
        }
    }

    pub(super) fn setup(&self) -> Setup<'_> {
        Setup {
            data: &self.data,
            search_path: &self.search_path,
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
        while let Ok((task, outcome)) = self.host.finished.try_recv() {
            let setup = self.host.setup();
            if let Err(error) = desktop::settle_run(&mut self.coordinator(), setup, &task, outcome)
            {
                eprintln!("Cannot record the run: {error}");
            }
            changed = true;
        }
        let orders = desktop::prepare_runs(&mut self.coordinator(), self.host.setup())
            .unwrap_or_else(|error| {
                eprintln!("Cannot start the runs: {error}");
                Vec::new()
            });
        for order in orders {
            let sender = self.host.sender.clone();
            thread::spawn(move || {
                let outcome = desktop::drive(&order).map_err(|error| error.to_string());
                drop(sender.send((order.task.clone(), outcome)));
            });
            changed = true;
        }
        changed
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
