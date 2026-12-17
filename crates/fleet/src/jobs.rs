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

pub trait Processes {
    fn identity(&self, pid: u32) -> Option<Identity>;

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

pub fn register_job(journal: &mut impl Durable, job: &Job) -> Result<(), ReplicaError> {
    journal.record(&[put(Scope::Engine, &key(job), job, 0)?])
}

pub fn cleanup_jobs(
    journal: &mut impl Durable,
    processes: &mut impl Processes,
    scope: &str,
) -> Result<Cleanup, ReplicaError> {
    let prefix = prefix(scope);
    let mut cleanup = Cleanup::default();
    let mut settled = Vec::new();
    for record in journal.records(Scope::Engine)? {
        if !record.key.starts_with(&prefix) {
            continue;
        }
        let job: Job = serde_json::from_value(record.value)?;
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
