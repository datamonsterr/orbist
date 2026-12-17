use std::collections::{BTreeMap, BTreeSet};

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, ReplicaError};
use serde::{Deserialize, Serialize};

use super::projects::allows;
use crate::journal;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Change {
    head: Option<String>,
    author: String,
    review_requested: bool,
    verified: BTreeSet<String>,
    verdicts: BTreeMap<String, (String, bool)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waiting {
    Grant,
    Head,
    Check,
    Review,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DeliveryError {
    #[error("delivery waits for {0:?}")]
    Waiting(Waiting),
    #[error("an author cannot review their own change")]
    OwnReview,
    #[error("delivery journal unavailable")]
    Journal,
}

impl From<ReplicaError> for DeliveryError {
    fn from(_: ReplicaError) -> Self {
        Self::Journal
    }
}

fn key(task: &TaskId) -> String {
    format!("delivery/{}", task.0)
}

fn load(home: &Coordinator, task: &TaskId) -> Result<Change, DeliveryError> {
    Ok(journal::get(home, &key(task))?.unwrap_or_default())
}

fn update(
    home: &mut Coordinator,
    task: &TaskId,
    change: impl FnOnce(&mut Change) -> Result<(), DeliveryError>,
) -> Result<(), DeliveryError> {
    let mut current = load(home, task)?;
    change(&mut current)?;
    let put = journal::put(key(task), &current)?;
    home.commit_with(None, &[put])
        .map_err(|_| DeliveryError::Journal)
}

pub fn propose_head(
    home: &mut Coordinator,
    task: &TaskId,
    author: &str,
    revision: &str,
) -> Result<(), DeliveryError> {
    update(home, task, |change| {
        author.clone_into(&mut change.author);
        change.head = Some(revision.to_owned());
        Ok(())
    })
}

pub fn request_review(home: &mut Coordinator, task: &TaskId) -> Result<(), DeliveryError> {
    update(home, task, |change| {
        change.review_requested = true;
        Ok(())
    })
}

pub fn record_verification(
    home: &mut Coordinator,
    task: &TaskId,
    revision: &str,
    passed: bool,
) -> Result<(), DeliveryError> {
    update(home, task, |change| {
        if passed {
            change.verified.insert(revision.to_owned());
        } else {
            change.verified.remove(revision);
        }
        Ok(())
    })
}

pub fn record_review(
    home: &mut Coordinator,
    task: &TaskId,
    reviewer: &str,
    revision: &str,
    approved: bool,
) -> Result<(), DeliveryError> {
    update(home, task, |change| {
        if change.author == reviewer {
            return Err(DeliveryError::OwnReview);
        }
        change
            .verdicts
            .insert(reviewer.to_owned(), (revision.to_owned(), approved));
        Ok(())
    })
}

pub fn head(home: &Coordinator, task: &TaskId) -> Result<Option<String>, DeliveryError> {
    Ok(load(home, task)?.head)
}

pub fn delivery_evidence(
    home: &Coordinator,
    task: &TaskId,
    revision: &str,
) -> Result<Vec<String>, DeliveryError> {
    let change = load(home, task)?;
    let checked = change
        .verified
        .contains(revision)
        .then(|| "check:passed".to_owned());
    let verdicts = change
        .verdicts
        .into_iter()
        .filter(|(_, (reviewed, _))| reviewed == revision)
        .map(|(reviewer, (_, approved))| {
            let verdict = if approved { "approved" } else { "rejected" };
            format!("{reviewer}:{verdict}")
        });
    Ok(checked.into_iter().chain(verdicts).collect())
}

pub fn mergeable(home: &Coordinator, task: &TaskId) -> Result<String, DeliveryError> {
    orbist_trace::skip!("Read-only grant and revision gate");
    if !allows(home, &task.0, "merge")? {
        return Err(DeliveryError::Waiting(Waiting::Grant));
    }
    verified_head(home, task)
}

pub fn verified_head(home: &Coordinator, task: &TaskId) -> Result<String, DeliveryError> {
    orbist_trace::skip!("Live delivery checks authority separately for each revision");
    let change = load(home, task)?;
    let wait = |waiting| Err(DeliveryError::Waiting(waiting));

    let Some(head) = change.head else {
        return wait(Waiting::Head);
    };
    if !change.verified.contains(&head) {
        return wait(Waiting::Check);
    }
    let on_head = || {
        change
            .verdicts
            .iter()
            .filter(|(reviewer, (revision, _))| **reviewer != change.author && *revision == head)
            .map(|(_, (_, approved))| *approved)
    };
    let rejected = on_head().any(|approved| !approved);
    if rejected || (change.review_requested && !on_head().any(|approved| approved)) {
        return wait(Waiting::Review);
    }
    Ok(head)
}
