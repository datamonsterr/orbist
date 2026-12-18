//! Production implementations behind the heavy-job gate, hooks and process
//! cleanup. Tests drive the same code with fake files and process tables.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use orbist_fleet::{Durable, Identity, Job, Processes, forget_job, register_job};

use super::{Load, LoadProbe, Ran, Shell};
use crate::{execution::Hook, health::host::parse_available_mib};

/// Heaviest load a heavy job may start under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_cpu_percent: u8,
    pub min_free_mib: u64,
}

impl Default for Limits {
    fn default() -> Self {
        orbist_trace::skip!("Default constant");
        Self {
            max_cpu_percent: 90,
            min_free_mib: 512,
        }
    }
}

/// Why the gate held a heavy job.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Busy {
    #[error("the machine is busy: {0}% CPU")]
    Cpu(u8),
    #[error("the machine is busy: only {0} MiB of memory free")]
    Memory(u64),
}

/// Holds a heavy job while the machine is over `limits`.
pub fn admit(load: Load, limits: Limits) -> Result<(), Busy> {
    orbist_trace::skip!("Pure decision; the heavy request records the held outcome");
    if load.cpu_percent > limits.max_cpu_percent {
        Err(Busy::Cpu(load.cpu_percent))
    } else if load.ram_mib < limits.min_free_mib {
        Err(Busy::Memory(load.ram_mib))
    } else {
        Ok(())
    }
}

/// CPU as the one-minute load average over the core count, from
/// `/proc/loadavg`.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn parse_cpu_percent(loadavg: &str, cores: u32) -> Option<u8> {
    orbist_trace::skip!("Pure parser");
    let load: f64 = loadavg.split_whitespace().next()?.parse().ok()?;
    let percent = (load / f64::from(cores.max(1)) * 100.0).clamp(0.0, 100.0);
    u8::try_from(percent.round() as u64).ok()
}

/// Samples the machine through `/proc`. Where `/proc` is missing the sample
/// reads as idle with ample memory, so the gate never blocks on a guess.
#[derive(Debug, Default)]
pub struct SystemLoad;

impl LoadProbe for SystemLoad {
    fn sample(&mut self) -> Load {
        orbist_trace::skip!("Read-only sample; the heavy request records the load");
        let cores =
            std::thread::available_parallelism().map_or(1, |n| u32::try_from(n.get()).unwrap_or(1));
        Load {
            cpu_percent: fs::read_to_string("/proc/loadavg")
                .ok()
                .and_then(|text| parse_cpu_percent(&text, cores))
                .unwrap_or(0),
            ram_mib: fs::read_to_string("/proc/meminfo")
                .ok()
                .and_then(|text| parse_available_mib(&text))
                .unwrap_or(u64::MAX),
        }
    }
}

/// Runs the executable `pre` before and `post` after a heavy command from a
/// private hooks directory. A missing file is no hook. A non-zero exit vetoes
/// (`pre`) or reports a failure (`post`) with the hook's output as the reason.
/// The command is passed as `ORBIST_OPERATION`; `post` also gets a truncated
/// `ORBIST_RESULT`.
#[derive(Debug, Clone)]
pub struct CommandHooks {
    directory: PathBuf,
}

const RESULT_LIMIT: usize = 4096;

impl CommandHooks {
    #[must_use]
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        orbist_trace::skip!("Constructor");
        Self {
            directory: directory.into(),
        }
    }

    fn run(&self, name: &str, operation: &str, result: Option<&str>) -> Result<(), String> {
        orbist_trace::skip!("The heavy request records hook outcomes without payloads");
        let path = self.directory.join(name);
        if !path.is_file() {
            return Ok(());
        }
        let mut command = Command::new(&path);
        command
            .env("ORBIST_OPERATION", operation)
            .stdin(Stdio::null());
        if let Some(result) = result {
            let end = (0..=result.len().min(RESULT_LIMIT))
                .rev()
                .find(|at| result.is_char_boundary(*at))
                .unwrap_or(0);
            command.env("ORBIST_RESULT", &result[..end]);
        }
        let finished = command.output().map_err(|error| error.to_string())?;
        if finished.status.success() {
            return Ok(());
        }
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&finished.stdout),
            String::from_utf8_lossy(&finished.stderr)
        );
        Err(if text.trim().is_empty() {
            format!("the {name} hook failed")
        } else {
            text
        })
    }
}

impl Hook for CommandHooks {
    fn before(&mut self, operation: &str) -> Result<(), String> {
        orbist_trace::skip!("The heavy request records hook outcomes");
        self.run("pre", operation, None)
    }

    fn after(&mut self, operation: &str, result: &str) -> Result<(), String> {
        orbist_trace::skip!("The heavy request records hook outcomes");
        self.run("post", operation, Some(result))
    }
}

/// The real process table. Identity is the kernel start time and command;
/// termination signals the process group of a registered leader.
#[derive(Debug, Default)]
pub struct SystemProcesses;

/// Start time and command from the text of `/proc/<pid>/stat` and
/// `/proc/<pid>/cmdline`. Field 22 of `stat` is the start time; the command
/// name in field 2 may hold spaces, so fields are counted after its closing
/// parenthesis.
#[must_use]
pub fn parse_identity(stat: &str, cmdline: &str) -> Option<Identity> {
    orbist_trace::skip!("Pure parser");
    let after = stat.rsplit_once(')')?.1;
    let started = after.split_whitespace().nth(19)?.parse().ok()?;
    Some(Identity {
        started,
        command: cmdline.replace('\0', " ").trim().to_owned(),
    })
}

impl Processes for SystemProcesses {
    fn identity(&self, pid: u32) -> Option<Identity> {
        orbist_trace::skip!("Read-only lookup; cleanup records the outcome");
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let cmdline = fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        parse_identity(&stat, &cmdline)
    }

    #[cfg(unix)]
    fn terminate(&mut self, pid: u32) -> bool {
        orbist_trace::skip!("Cleanup records the outcome");
        use rustix::process::{Pid, Signal, getpgid, kill_process_group};
        let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
            return false;
        };
        // Only a group Orbist led: a job is spawned as its own group leader.
        if getpgid(Some(pid)).ok() != Some(pid) {
            return false;
        }
        kill_process_group(pid, Signal::TERM).is_ok()
    }

    #[cfg(not(unix))]
    fn terminate(&mut self, _pid: u32) -> bool {
        orbist_trace::skip!("Unsupported platform; the job stays unresolved");
        false
    }
}

/// A [`Shell`] that starts each command as its own process group and journals
/// it as a job while it runs, so cleanup can stop what a crash left behind.
pub struct TrackedShell<'a, J: Durable> {
    pub directory: &'a Path,
    pub journal: &'a mut J,
    pub scope: &'a str,
}

impl<J: Durable> Shell for TrackedShell<'_, J> {
    fn run(&mut self, command: &str) -> Ran {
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
                orbist_trace::event!("job.spawn_failed", "scope": self.scope);
                return Ran {
                    succeeded: false,
                    output: error.to_string(),
                };
            }
        };
        let job = SystemProcesses.identity(child.id()).map(|identity| Job {
            pid: child.id(),
            identity,
            scope: self.scope.to_owned(),
        });
        if let Some(job) = &job {
            let registered = register_job(self.journal, job).is_ok();
            orbist_trace::event!("job.registered", "scope": self.scope, "journaled": registered);
        }
        let finished = child.wait_with_output();
        if let Some(job) = &job {
            let forgotten = forget_job(self.journal, job).is_ok();
            orbist_trace::event!("job.finished", "scope": self.scope, "forgotten": forgotten);
        }
        match finished {
            Ok(finished) => Ran {
                succeeded: finished.status.success(),
                output: format!(
                    "{}{}",
                    String::from_utf8_lossy(&finished.stdout),
                    String::from_utf8_lossy(&finished.stderr)
                ),
            },
            Err(error) => Ran {
                succeeded: false,
                output: error.to_string(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_holds_busy_and_starved_machines() {
        let limits = Limits::default();
        let load = |cpu_percent, ram_mib| Load {
            cpu_percent,
            ram_mib,
        };
        assert_eq!(admit(load(50, 4096), limits), Ok(()));
        assert_eq!(admit(load(95, 4096), limits), Err(Busy::Cpu(95)));
        assert_eq!(admit(load(10, 100), limits), Err(Busy::Memory(100)));
    }

    #[test]
    fn load_and_identity_parse_proc_text() {
        assert_eq!(parse_cpu_percent("2.00 1.00 0.50 1/100 42", 4), Some(50));
        assert_eq!(parse_cpu_percent("9.00 1 1 1/1 1", 2), Some(100));
        assert_eq!(parse_cpu_percent("junk", 2), None);
        let stat = "123 (my (cmd)) S 1 123 123 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 987654 1 2";
        assert_eq!(
            parse_identity(stat, "sh\0-c\0sleep 9\0"),
            Some(Identity {
                started: 987_654,
                command: "sh -c sleep 9".into()
            })
        );
    }

    struct Table(Vec<(u32, Identity)>, Vec<u32>);

    impl Processes for Table {
        fn identity(&self, pid: u32) -> Option<Identity> {
            self.0
                .iter()
                .find(|(p, _)| *p == pid)
                .map(|(_, i)| i.clone())
        }

        fn terminate(&mut self, pid: u32) -> bool {
            self.1.push(pid);
            true
        }
    }

    fn who(started: u64) -> Identity {
        Identity {
            started,
            command: "sleep 9".into(),
        }
    }

    #[test]
    fn cleanup_stops_only_the_process_orbist_started() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = orbist_store::Store::open(&dir.path().join("jobs.redb")).unwrap();
        for pid in [10, 11, 12] {
            let job = Job {
                pid,
                identity: who(1),
                scope: "commands".into(),
            };
            register_job(&mut journal, &job).unwrap();
        }
        // 10 is still ours, 11 was reused by another program, 12 is gone.
        let mut table = Table(vec![(10, who(1)), (11, who(2))], Vec::new());
        let done = orbist_fleet::cleanup_jobs(&mut journal, &mut table, "commands").unwrap();
        assert_eq!(done.terminated, vec![10]);
        assert_eq!(done.unresolved, vec![11]);
        assert_eq!(table.1, vec![10]);
    }

    #[cfg(unix)]
    #[test]
    fn tracked_shell_runs_registers_and_forgets_a_command() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = orbist_store::Store::open(&dir.path().join("jobs.redb")).unwrap();
        let ran = TrackedShell {
            directory: dir.path(),
            journal: &mut journal,
            scope: "commands",
        }
        .run("echo tracked; echo problem >&2; exit 3");
        assert!(!ran.succeeded);
        assert!(ran.output.contains("tracked") && ran.output.contains("problem"));
        let left = orbist_fleet::Durable::records(&journal, orbist_store::Scope::Engine).unwrap();
        assert!(left.iter().all(|r| !r.key.starts_with("job/")), "{left:?}");
    }

    #[cfg(unix)]
    #[test]
    fn hooks_veto_and_report_by_exit_status() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut hooks = CommandHooks::new(dir.path());
        assert_eq!(hooks.before("make"), Ok(()));
        let write = |name: &str, body: &str| {
            let path = dir.path().join(name);
            fs::write(&path, body).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        write(
            "pre",
            "#!/bin/sh\n[ \"$ORBIST_OPERATION\" = make ] || exit 0\necho no make\nexit 1\n",
        );
        write("post", "#!/bin/sh\n[ \"$ORBIST_RESULT\" = ok ]\n");
        assert_eq!(hooks.before("make").unwrap_err().trim(), "no make");
        assert_eq!(hooks.before("test"), Ok(()));
        assert_eq!(hooks.after("make", "ok"), Ok(()));
        assert!(hooks.after("make", "bad").is_err());
    }
}
