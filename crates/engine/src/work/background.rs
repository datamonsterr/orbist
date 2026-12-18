//! One heavy job at a time, started in the background so the service stays
//! free to report its state and stop it.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, channel},
    },
    thread,
    time::{Duration, Instant},
};

use super::{
    Busy, CommandLimits, Limits, Load, Observer, Ran, Shell, ShellHooks, admit, run_observed,
};
use crate::execution::{Hook, Scrubber};

const OUTPUT_LIMIT: usize = 8192;

/// The heavy job that is running now.
#[derive(Debug, Clone)]
pub struct Running {
    pub pid: Option<u32>,
    pub command: String,
    pub started: Instant,
}

/// How the last heavy job ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub succeeded: bool,
    pub stopped: bool,
    pub output: String,
    pub hook_failure: Option<String>,
}

struct Slot {
    running: Option<Running>,
    stop: Option<Arc<AtomicBool>>,
    last: Option<Finished>,
}

static SLOT: Mutex<Slot> = Mutex::new(Slot {
    running: None,
    stop: None,
    last: None,
});

fn slot() -> MutexGuard<'static, Slot> {
    orbist_trace::skip!("Lock helper");
    SLOT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a heavy job is running.
#[must_use]
pub fn heavy_running() -> bool {
    orbist_trace::skip!("Read-only state");
    slot().running.is_some()
}

/// The gate and job state the Devices page shows.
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
        running: slot.running.clone(),
        last: slot.last.clone(),
    }
}

/// Ends the running heavy job and its process group. Returns whether a job
/// was running.
#[must_use]
pub fn stop_heavy() -> bool {
    let slot = slot();
    let running = slot.running.is_some();
    if let Some(stop) = &slot.stop {
        stop.store(true, Ordering::Relaxed);
    }
    orbist_trace::event!("heavy.stop", "running": running);
    running
}

/// Runs only the `before` hook; the background job runs `after` when it ends.
pub struct BeforeOnly<H>(pub H);

impl<H: Hook> Hook for BeforeOnly<H> {
    fn before(&mut self, operation: &str) -> Result<(), String> {
        orbist_trace::skip!("Delegates to the wrapped hook");
        self.0.before(operation)
    }

    fn after(&mut self, _operation: &str, _result: &str) -> Result<(), String> {
        orbist_trace::skip!("The background job runs the post hook");
        Ok(())
    }
}

/// A [`Shell`] that starts the command on a thread under the usual command
/// limits and returns at once. The thread runs the `post` hook and records how
/// the job ended. Read [`DetachedShell::pid`] afterwards to register the job.
pub struct DetachedShell<'a> {
    pub directory: &'a Path,
    pub post: Option<String>,
    started: Option<Receiver<u32>>,
}

impl<'a> DetachedShell<'a> {
    #[must_use]
    pub fn new(directory: &'a Path, post: Option<String>) -> Self {
        orbist_trace::skip!("Constructor");
        Self {
            directory,
            post,
            started: None,
        }
    }

    /// The started job's process id, once the command has launched.
    pub fn pid(&mut self) -> Option<u32> {
        orbist_trace::skip!("Waits briefly for the launch; the heavy request records the start");
        self.started
            .take()?
            .recv_timeout(Duration::from_secs(2))
            .ok()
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

fn mask(text: &str) -> String {
    orbist_trace::skip!("Pure redaction helper");
    Scrubber::new(std::iter::empty()).map_or_else(
        |_| String::new(),
        |scrubber| {
            scrubber
                .text(&tail(text))
                .value()
                .as_str()
                .unwrap_or_default()
                .to_owned()
        },
    )
}

fn finish(directory: &Path, command: &str, ran: &Ran, post: Option<String>, stop: &AtomicBool) {
    orbist_trace::skip!("Records the finished job; the event follows below");
    let mut hooks = ShellHooks {
        directory,
        pre: None,
        post,
    };
    let hook_failure = hooks.after(command, &ran.output).err();
    let stopped = stop.load(Ordering::Relaxed);
    orbist_trace::event!("heavy.finished", "succeeded": ran.succeeded, "stopped": stopped);
    let mut slot = slot();
    slot.last = Some(Finished {
        succeeded: ran.succeeded,
        stopped,
        output: mask(&ran.output),
        hook_failure: hook_failure.map(|failure| mask(&failure)),
    });
    slot.running = None;
    slot.stop = None;
}

impl Shell for DetachedShell<'_> {
    fn run(&mut self, command: &str, limits: CommandLimits) -> Ran {
        orbist_trace::skip!("The thread records the finished job");
        if heavy_running() {
            return Ran {
                succeeded: false,
                output: "a heavy job is already running".to_owned(),
            };
        }
        let (sender, receiver) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut slot = slot();
            slot.running = Some(Running {
                pid: None,
                command: command.to_owned(),
                started: Instant::now(),
            });
            slot.stop = Some(Arc::clone(&stop));
        }
        let observer = Observer {
            started: Box::new(move |pid| {
                if let Some(running) = slot().running.as_mut() {
                    running.pid = Some(pid);
                }
                sender.send(pid).ok();
            }),
            stop: Arc::clone(&stop),
        };
        let (directory, command, post): (PathBuf, String, Option<String>) = (
            self.directory.to_owned(),
            command.to_owned(),
            self.post.take(),
        );
        thread::spawn(move || {
            let ran = run_observed(&directory, &command, limits, Some(&observer));
            finish(&directory, &command, &ran, post, &stop);
        });
        self.started = Some(receiver);
        Ran {
            succeeded: true,
            output: "started in the background".to_owned(),
        }
    }
}
