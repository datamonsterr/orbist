use std::{
    fs,
    path::Path,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

pub const LOCK: &str = "service.lock";

static DESKTOP_STARTED: AtomicBool = AtomicBool::new(false);
static LOCAL: AtomicUsize = AtomicUsize::new(0);
static REMOTE: AtomicUsize = AtomicUsize::new(0);
static HELD: OnceLock<fs::File> = OnceLock::new();

pub(crate) struct Present(&'static AtomicUsize);

impl Drop for Present {
    fn drop(&mut self) {
        orbist_trace::skip!("Counts one fewer attached peer; the connection records its own end");
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn enter(counter: &'static AtomicUsize) -> Present {
    orbist_trace::skip!("Counts one more attached peer; the connection records its own start");
    counter.fetch_add(1, Ordering::SeqCst);
    Present(counter)
}

pub(crate) fn local() -> Present {
    orbist_trace::skip!("Counts a desktop watching over the local socket");
    enter(&LOCAL)
}

pub(crate) fn remote() -> Present {
    orbist_trace::skip!("Counts a remote desktop or phone connection");
    enter(&REMOTE)
}

pub(crate) fn attached() -> (usize, usize) {
    orbist_trace::skip!("Read-only count of attached peers for the idle check");
    (LOCAL.load(Ordering::SeqCst), REMOTE.load(Ordering::SeqCst))
}

pub(crate) fn mark_desktop_started(command: &crate::args::Command) {
    orbist_trace::skip!("Records the launch flag the desktop passes to a service it starts");
    let started = matches!(
        command,
        crate::args::Command::Coordinator {
            desktop_started: true,
            ..
        }
    );
    DESKTOP_STARTED.store(started, Ordering::SeqCst);
}

pub(crate) fn desktop_started() -> bool {
    orbist_trace::skip!("Read-only launch marker check for the idle check");
    DESKTOP_STARTED.load(Ordering::SeqCst)
}

pub(crate) fn locked() -> bool {
    orbist_trace::skip!("Read-only check that this service holds its lock for the idle check");
    HELD.get().is_some()
}

pub(crate) fn hold(directory: &Path) {
    let held = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(LOCK))
        .is_ok_and(|file| file.try_lock().is_ok() && HELD.set(file).is_ok());
    orbist_trace::event!("service.lock_held", "held": held);
}

pub(crate) fn restartable(
    (started, locked): (bool, bool),
    signing_in: bool,
    ((local, remote), watching): ((usize, usize), usize),
    runs: Option<&[orbist_engine::desktop::RunState]>,
) -> bool {
    use orbist_engine::desktop::RunState;
    let owned = started && locked;
    let idle = owned
        && !signing_in
        && local <= watching
        && remote == 0
        && runs.is_some_and(|runs| {
            runs.iter()
                .all(|state| matches!(state, RunState::Done | RunState::Failed))
        });
    orbist_trace::event!("service.shutdown_checked", "allowed": idle, "owned": owned,
        "locked": locked, "signing_in": signing_in, "local": local, "remote": remote,
        "watching": watching);
    idle
}

#[cfg(test)]
mod tests {
    use orbist_engine::desktop::RunState;

    use super::*;

    const IDLE: [RunState; 2] = [RunState::Done, RunState::Failed];

    fn allowed(
        (started, locked): (bool, bool),
        signing_in: bool,
        peers: ((usize, usize), usize),
        runs: Option<&[RunState]>,
    ) -> bool {
        restartable((started, locked), signing_in, peers, runs)
    }

    #[test]
    fn an_idle_locked_service_started_by_the_desktop_may_restart() {
        assert!(allowed((true, true), false, ((1, 0), 1), Some(&IDLE)));
        assert!(allowed((true, true), false, ((0, 0), 0), Some(&[])));
    }

    #[test]
    fn a_service_without_the_marker_or_the_lock_never_restarts() {
        assert!(!allowed((false, true), false, ((0, 0), 0), Some(&IDLE)));
        assert!(!allowed((true, false), false, ((0, 0), 0), Some(&IDLE)));
    }

    #[test]
    fn an_open_sign_in_blocks_a_restart() {
        assert!(!allowed((true, true), true, ((0, 0), 0), Some(&IDLE)));
    }

    #[test]
    fn any_watcher_other_than_the_requester_blocks_a_restart() {
        assert!(!allowed((true, true), false, ((1, 0), 0), Some(&IDLE)));
        assert!(!allowed((true, true), false, ((2, 0), 1), Some(&IDLE)));
        assert!(!allowed((true, true), false, ((1, 1), 1), Some(&IDLE)));
        assert!(!allowed((true, true), false, ((0, 1), 0), Some(&IDLE)));
    }

    #[test]
    fn unreadable_or_active_runs_count_as_busy() {
        assert!(!allowed((true, true), false, ((0, 0), 0), None));
        for state in [
            RunState::Waiting,
            RunState::WaitingOnUser,
            RunState::Working,
        ] {
            assert!(!allowed(
                (true, true),
                false,
                ((0, 0), 0),
                Some(&[RunState::Done, state])
            ));
        }
    }
}
