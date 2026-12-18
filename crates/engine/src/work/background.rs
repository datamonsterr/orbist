use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Mutex, MutexGuard, PoisonError},
    thread,
    time::Instant,
};

use orbist_fleet::{Durable, Identity, Job, Processes, forget_job, register_job};
use orbist_store::Store;

use super::{Busy, CommandHooks, Limits, Load, Ran, Shell, SystemProcesses, admit};
use crate::execution::{Hook, Scrubber};

const OUTPUT_LIMIT: usize = 8192;

#[derive(Debug, Clone)]
pub struct Running {
    pub pid: u32,
    pub command: String,
    pub started: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub succeeded: bool,
    pub stopped: bool,
    pub output: String,
    pub hook_failure: Option<String>,
}

struct Slot {
    running: Option<(Running, Option<Identity>)>,
    stopping: bool,
    last: Option<Finished>,
}

static SLOT: Mutex<Slot> = Mutex::new(Slot {
    running: None,
    stopping: false,
    last: None,
});

fn slot() -> MutexGuard<'static, Slot> {
    orbist_trace::skip!("Lock helper");
    SLOT.lock().unwrap_or_else(PoisonError::into_inner)
}

#[must_use]
pub fn heavy_running() -> bool {
    orbist_trace::skip!("Read-only state");
    slot().running.is_some()
}

#[derive(Debug, Clone)]
pub struct HeavyState {
    pub load: Load,
    pub busy: Option<Busy>,
    pub running: Option<Running>,
    pub last: Option<Finished>,
}

#[must_use]
pub fn heavy_state(load: Load, limits: Limits) -> HeavyState {
    orbist_trace::skip!("Read-only state; the status request is a frequent poll");
    let slot = slot();
    HeavyState {
        load,
        busy: admit(load, limits).err(),
        running: slot.running.as_ref().map(|(running, _)| running.clone()),
        last: slot.last.clone(),
    }
}

pub fn stop_heavy() -> bool {
    let mut slot = slot();
    let Some((running, identity)) = slot.running.clone() else {
        orbist_trace::event!("heavy.stop_idle");
        return false;
    };
    let mut table = SystemProcesses;
    if identity.is_some() && table.identity(running.pid) != identity {
        orbist_trace::event!("heavy.stop_unresolved");
        return false;
    }
    let sent = table.terminate(running.pid);
    slot.stopping |= sent;
    orbist_trace::event!("heavy.stop_sent", "sent": sent);
    sent
}

pub struct BeforeOnly<H>(pub H);

impl<H: Hook> Hook for BeforeOnly<H> {
    fn before(&mut self, operation: &str) -> Result<(), String> {
        orbist_trace::skip!("Delegates to the wrapped hook");
        self.0.before(operation)
    }

    fn after(&mut self, _operation: &str, _result: &str) -> Result<(), String> {
        orbist_trace::skip!("The background watcher runs the post hook");
        Ok(())
    }
}

pub struct Started {
    child: Child,
    job: Option<Job>,
}

pub struct DetachedShell<'a, J: Durable> {
    pub directory: &'a std::path::Path,
    pub journal: &'a mut J,
    pub scope: &'a str,
    pub started: Option<Started>,
}

impl<J: Durable> Shell for DetachedShell<'_, J> {
    fn run(&mut self, command: &str) -> Ran {
        if heavy_running() {
            return Ran {
                succeeded: false,
                output: "a heavy job is already running".to_owned(),
            };
        }
        let (program, flag) = if cfg!(windows) {
            ("cmd", "/C")
        } else {
            ("sh", "-c")
        };
        let mut process = Command::new(program);
        process
            .args([flag, command])
            .current_dir(self.directory)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut process, 0);
        let child = match process.spawn() {
            Ok(child) => child,
            Err(error) => {
                orbist_trace::event!("heavy.spawn_failed");
                return Ran {
                    succeeded: false,
                    output: error.to_string(),
                };
            }
        };
        let identity = SystemProcesses.identity(child.id());
        let job = identity.clone().map(|identity| Job {
            pid: child.id(),
            identity,
            scope: self.scope.to_owned(),
        });
        if let Some(job) = &job {
            let journaled = register_job(self.journal, job).is_ok();
            orbist_trace::event!("heavy.started", "pid": child.id(), "journaled": journaled);
        }
        slot().running = Some((
            Running {
                pid: child.id(),
                command: command.to_owned(),
                started: Instant::now(),
            },
            identity,
        ));
        self.started = Some(Started { child, job });
        Ran {
            succeeded: true,
            output: "started in the background".to_owned(),
        }
    }
}

fn tail(text: &str) -> String {
    orbist_trace::skip!("Pure text helper");
    let start = text.len().saturating_sub(OUTPUT_LIMIT);
    let start = (start..=text.len())
        .find(|at| text.is_char_boundary(*at))
        .unwrap_or(text.len());
    text[start..].to_owned()
}

pub fn watch_heavy(started: Started, jobs: PathBuf, hooks: PathBuf, command: String) {
    thread::spawn(move || {
        let Started { child, job } = started;
        let (succeeded, text) = match child.wait_with_output() {
            Ok(done) => (
                done.status.success(),
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&done.stdout),
                    String::from_utf8_lossy(&done.stderr)
                ),
            ),
            Err(error) => (false, error.to_string()),
        };
        if let (Some(job), Ok(mut journal)) = (&job, Store::open(&jobs)) {
            forget_job(&mut journal, job).ok();
        }
        let hook_failure = CommandHooks::new(hooks).after(&command, &text).err();
        let mask = |text: &str| match Scrubber::new(std::iter::empty()) {
            Ok(scrubber) => scrubber
                .text(&tail(text))
                .value()
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            Err(_) => String::new(),
        };
        let mut slot = slot();
        let stopped = slot.stopping;
        orbist_trace::event!("heavy.finished", "succeeded": succeeded, "stopped": stopped);
        slot.last = Some(Finished {
            succeeded,
            stopped,
            output: mask(&text),
            hook_failure: hook_failure.map(|failure| mask(&failure)),
        });
        slot.running = None;
        slot.stopping = false;
    });
}
