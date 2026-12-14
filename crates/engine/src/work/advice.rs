use std::collections::BTreeSet;

use orbist_domain::projects::ProjectId;
use orbist_fleet::{Coordinator, ReplicaError};
use serde::{Deserialize, Serialize};

use super::{MemoryError, preferences};
use crate::journal;

const REPEATS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Advice {
    Preference,
    Guard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: Advice,
    pub subject: String,
    pub evidence: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Interaction {
    corrections: Vec<String>,
}

impl Interaction {
    #[must_use]
    pub fn corrections(&self) -> &[String] {
        &self.corrections
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Observed {
    kind: Advice,
    subject: String,
    evidence: BTreeSet<String>,
    dismissed: BTreeSet<String>,
}

fn prefix(project: ProjectId) -> String {
    format!("advice/{}/", project.0)
}

fn key(project: ProjectId, kind: Advice, subject: &str) -> String {
    format!("{}{kind:?}/{subject}", prefix(project))
}

fn observed(
    home: &Coordinator,
    project: ProjectId,
    kind: Advice,
    subject: &str,
) -> Result<Observed, ReplicaError> {
    let known = journal::get(home, &key(project, kind, subject))?;
    Ok(known.unwrap_or_else(|| Observed {
        kind,
        subject: subject.to_owned(),
        evidence: BTreeSet::new(),
        dismissed: BTreeSet::new(),
    }))
}

fn store(
    home: &mut Coordinator,
    project: ProjectId,
    observed: &Observed,
) -> Result<(), MemoryError> {
    let key = key(project, observed.kind, &observed.subject);
    Ok(home.commit_with(None, &[journal::put(key, observed)?])?)
}

fn note(
    home: &mut Coordinator,
    project: ProjectId,
    kind: Advice,
    subject: &str,
    evidence: &str,
) -> Result<(), MemoryError> {
    let mut known = observed(home, project, kind, subject)?;
    known.evidence.insert(evidence.to_owned());
    store(home, project, &known)
}

pub fn note_correction(
    home: &mut Coordinator,
    project: ProjectId,
    correction: &str,
    evidence: &str,
) -> Result<(), MemoryError> {
    note(home, project, Advice::Preference, correction, evidence)
}

pub fn note_failure(
    home: &mut Coordinator,
    project: ProjectId,
    failure: &str,
    evidence: &str,
    reproducible: bool,
) -> Result<(), MemoryError> {
    if reproducible {
        note(home, project, Advice::Guard, failure, evidence)
    } else {
        Ok(())
    }
}

pub fn correct(
    home: &mut Coordinator,
    project: ProjectId,
    interaction: &mut Interaction,
    correction: &str,
    evidence: &str,
) -> Result<(), MemoryError> {
    interaction.corrections.push(correction.to_owned());
    note_correction(home, project, correction, evidence)
}

pub fn dismiss(
    home: &mut Coordinator,
    project: ProjectId,
    kind: Advice,
    subject: &str,
) -> Result<(), MemoryError> {
    let mut known = observed(home, project, kind, subject)?;
    known.dismissed.clone_from(&known.evidence);
    store(home, project, &known)
}

pub fn suggestions(
    home: &Coordinator,
    project: ProjectId,
) -> Result<Vec<Suggestion>, ReplicaError> {
    let known = journal::list::<Observed>(home, &prefix(project))?;
    let lasting = preferences(home, project)?;
    Ok(known
        .into_iter()
        .filter(|observed| {
            observed.evidence.len() >= REPEATS
                && !observed.evidence.is_subset(&observed.dismissed)
                && !(observed.kind == Advice::Preference && lasting.contains(&observed.subject))
        })
        .map(|observed| Suggestion {
            kind: observed.kind,
            subject: observed.subject,
            evidence: observed.evidence.into_iter().collect(),
        })
        .collect())
}
