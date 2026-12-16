use std::{
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread::{self, JoinHandle},
};

use orbist_domain::tasks::AttemptRef;
use orbist_engine::execution::{
    Ask, Client, DriveError, Harness, NativeLaunch, Opening, Process, Programs, Scrubber, Turn,
    converse, native_launch,
};
use orbist_protocol::workload::Order;

use super::config::ensure_private_dir;

pub(super) enum RunUpdate {
    Session {
        attempt: AttemptRef,
        session: String,
    },
    Finished {
        attempt: AttemptRef,
        cancelled: bool,
        outcome: Result<Turn, DriveError>,
    },
}

pub(super) struct ActiveRun {
    pub stop: Arc<AtomicBool>,
    pub handle: Option<JoinHandle<()>>,
}

struct WorkerClient {
    attempt: AttemptRef,
    grants: Vec<String>,
    stop: Arc<AtomicBool>,
    updates: Sender<RunUpdate>,
}

impl Client for WorkerClient {
    fn started(&self, session: &str) {
        drop(self.updates.send(RunUpdate::Session {
            attempt: self.attempt.clone(),
            session: session.to_owned(),
        }));
    }

    fn allow(&self, ask: &Ask) -> bool {
        if self.stop.load(Ordering::SeqCst) {
            return false;
        }
        self.grants
            .iter()
            .any(|grant| grant == &ask.tool || grant.split('+').any(|part| part == ask.tool))
    }
}

pub(super) fn scrub_text(text: &str) -> String {
    Scrubber::new(std::iter::empty()).map_or_else(
        |_| text.to_owned(),
        |scrubber| {
            scrubber
                .text(text)
                .value()
                .as_str()
                .map_or_else(|| text.to_owned(), str::to_owned)
        },
    )
}

pub(super) fn spawn_native(
    directory: &Path,
    programs: &Programs,
    harness: Harness,
    order: &Order,
    workspace: &Path,
    updates: Sender<RunUpdate>,
    check: impl FnOnce() -> io::Result<()>,
) -> io::Result<(u32, ActiveRun)> {
    let mut launch = if matches!(harness, Harness::Codex | Harness::Claude)
        && order.profile.account == super::config::expected_account(&order.profile.driver)
    {
        NativeLaunch::system(harness)
    } else {
        let driver_root = directory.join("drivers").join(&order.profile.account);
        ensure_private_dir(&driver_root)?;
        native_launch(harness, &driver_root)
    }
    .ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "driver has no native launch configuration",
        )
    })?;
    let instructions = (!order.instructions.is_empty()).then(|| order.instructions.join("\n"));
    if let Some(text) = &instructions {
        launch = launch.instructed(harness, text);
    }
    let stop = Arc::new(AtomicBool::new(false));
    let run = format!("{}/{}", order.attempt.task_id.0, order.attempt.attempt_id.0);
    let mut process =
        Process::spawn_checked(&launch, programs, workspace, &run, Arc::clone(&stop), check)?;
    let pid = process.id();

    let attempt = order.attempt.clone();
    let prompt = order.prompt.clone();
    let grants = order.profile.grants.clone();
    let work_dir = workspace.to_path_buf();
    let stop_for_thread = Arc::clone(&stop);

    let handle = thread::spawn(move || {
        let client = WorkerClient {
            attempt: attempt.clone(),
            grants,
            stop: Arc::clone(&stop_for_thread),
            updates: updates.clone(),
        };
        let opening = Opening {
            instructions: instructions.as_deref(),
            client: Some(&client),
            ..Opening::in_directory(&work_dir)
        };
        let outcome = converse(harness, &mut process, &opening, &prompt);
        let cancelled = stop_for_thread.load(Ordering::SeqCst);
        drop(process);
        drop(updates.send(RunUpdate::Finished {
            attempt,
            cancelled,
            outcome,
        }));
    });

    Ok((
        pid,
        ActiveRun {
            stop,
            handle: Some(handle),
        },
    ))
}
