use orbist_store::{Change, Scope};
use serde::{Deserialize, Serialize};

use crate::{Durable, ReplicaError, durable::put};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub started: u64,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub pid: u32,
    pub identity: Identity,
    pub scope: String,
}

/// The process table cleanup consults. The engine provides the production
/// implementation; tests supply a fake table.
pub trait Processes {
    /// The start time and command of the live process `pid`, or `None` when it
    /// is gone.
    fn identity(&self, pid: u32) -> Option<Identity>;

    /// Stops the process group Orbist started with leader `pid`. Returns
    /// `false` when it could not be stopped.
    fn terminate(&mut self, pid: u32) -> bool;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cleanup {
    pub terminated: Vec<u32>,
    pub unresolved: Vec<u32>,
}

fn prefix(scope: &str) -> String {
    format!("job/{scope}/")
}

fn key(job: &Job) -> String {
    format!("{}{}", prefix(&job.scope), job.pid)
}

/// Records a process Orbist started so a later cleanup can find it.
pub fn register_job(journal: &mut impl Durable, job: &Job) -> Result<(), ReplicaError> {
    journal.record(&[put(Scope::Engine, &key(job), job, 0)?])
}

/// Drops the record of a job that finished normally.
pub fn forget_job(journal: &mut impl Durable, job: &Job) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Bookkeeping; the caller records the command outcome");
    journal.record(&[Change::Delete {
        scope: Scope::Engine,
        key: key(job),
    }])
}

/// Terminates the registered jobs of `scope` that are still the process Orbist
/// started. A pid whose identity changed (reused by another program) is never
/// signalled and is reported in `unresolved` with its record kept.
pub fn cleanup_jobs(
    journal: &mut impl Durable,
    processes: &mut impl Processes,
    scope: &str,
) -> Result<Cleanup, ReplicaError> {
    orbist_trace::skip!("Scoped cleanup delegates to the matching job filter");
    cleanup_matching(journal, processes, scope, None)
}

pub fn cleanup_matching(
    journal: &mut impl Durable,
    processes: &mut impl Processes,
    scope: &str,
    pid: Option<u32>,
) -> Result<Cleanup, ReplicaError> {
    orbist_trace::skip!("Caller records the aggregate cleanup result");
    let prefix = prefix(scope);
    let mut cleanup = Cleanup::default();
    let mut settled = Vec::new();
    for record in journal.records(Scope::Engine)? {
        if !record.key.starts_with(&prefix) {
            continue;
        }
        let job: Job = serde_json::from_value(record.value)?;
        if job.scope != scope || pid.is_some_and(|p| p != job.pid) || job.pid == 0 {
            continue;
        }
        match processes.identity(job.pid) {
            Some(running) if running != job.identity => {
                cleanup.unresolved.push(job.pid);
                continue;
            }
            Some(_) if !processes.terminate(job.pid) => {
                cleanup.unresolved.push(job.pid);
                continue;
            }
            Some(_) => cleanup.terminated.push(job.pid),
            None => {}
        }
        settled.push(Change::Delete {
            scope: Scope::Engine,
            key: record.key,
        });
    }
    journal.record(&settled)?;
    Ok(cleanup)
}
