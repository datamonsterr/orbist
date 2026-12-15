use orbist_fleet::{Durable, ReplicaError};
use serde::{Deserialize, Serialize};

use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interrupted {
    pub task: String,
    pub point: Option<String>,
    pub finished: bool,
    resumed_in: usize,
}

impl Interrupted {
    #[must_use]
    pub fn resumed_from(&self) -> String {
        match &self.point {
            Some(point) => format!("{}:{point}", self.task),
            None => self.task.clone(),
        }
    }
}

const TASKS: &str = "recovery/task/";
const STARTS: &str = "recovery/starts";

fn key(task: &str) -> String {
    format!("{TASKS}{task}")
}

fn tracked(journal: &impl Durable, task: &str) -> Result<Option<Interrupted>, ReplicaError> {
    journal::read(journal, &key(task))
}

fn keep(journal: &mut impl Durable, known: &Interrupted) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(key(&known.task), known)?])
}

pub fn start_attempt(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    if tracked(journal, task)?.is_some() {
        return Ok(());
    }
    let known = Interrupted {
        task: task.to_owned(),
        point: None,
        finished: false,
        resumed_in: 0,
    };
    keep(journal, &known)?;
    orbist_trace::event!("recovery.attempt_started", "task": task);
    Ok(())
}

pub fn save_point(journal: &mut impl Durable, task: &str, point: &str) -> Result<(), ReplicaError> {
    start_attempt(journal, task)?;
    match tracked(journal, task)? {
        Some(known) => {
            keep(
                journal,
                &Interrupted {
                    point: Some(point.to_owned()),
                    ..known
                },
            )?;
            orbist_trace::event!("recovery.point_saved", "task": task, "point": point);
            Ok(())
        }
        None => Ok(()),
    }
}

pub fn finish_attempt(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    match tracked(journal, task)? {
        Some(known) => {
            keep(
                journal,
                &Interrupted {
                    finished: true,
                    ..known
                },
            )?;
            orbist_trace::event!("recovery.attempt_finished", "task": task);
            Ok(())
        }
        None => Ok(()),
    }
}

pub fn attempts(journal: &impl Durable) -> Result<Vec<Interrupted>, ReplicaError> {
    journal::scan(journal, TASKS)
}

pub fn service_starts(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    let restarts: Vec<String> = journal::read(journal, STARTS)?.unwrap_or_default();
    Ok(std::iter::once("initial".to_owned())
        .chain(restarts)
        .collect())
}

pub fn record_start(journal: &mut impl Durable, cause: &str) -> Result<(), ReplicaError> {
    let mut restarts: Vec<String> = journal::read(journal, STARTS)?.unwrap_or_default();
    restarts.push(cause.to_owned());
    journal.record(&[journal::put(STARTS.to_owned(), &restarts)?])
}

pub fn interrupted(journal: &impl Durable) -> Result<Vec<Interrupted>, ReplicaError> {
    let start = service_starts(journal)?.len() - 1;
    Ok(attempts(journal)?
        .into_iter()
        .filter(|known| !known.finished && known.resumed_in < start)
        .collect())
}

pub fn dispatch_recovery(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    let start = service_starts(journal)?.len() - 1;
    match tracked(journal, task)? {
        Some(known) => {
            let point = known.point.clone();
            keep(
                journal,
                &Interrupted {
                    resumed_in: start,
                    ..known
                },
            )?;
            orbist_trace::event!(
                "recovery.dispatched",
                "task": task,
                "start": start,
                "point": point,
            );
            Ok(())
        }
        None => Ok(()),
    }
}

pub fn resumed(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    Ok(attempts(journal)?
        .iter()
        .filter(|known| known.resumed_in > 0)
        .map(Interrupted::resumed_from)
        .collect())
}

pub fn interrupted_point(journal: &impl Durable, task: &str) -> Result<String, ReplicaError> {
    Ok(tracked(journal, task)?
        .and_then(|known| known.point)
        .unwrap_or_default())
}
