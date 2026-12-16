use std::collections::BTreeSet;

use orbist_domain::projects::ProjectId;
use orbist_fleet::{Coordinator, ReplicaError};
use serde::{Deserialize, Serialize};

use super::{MemoryError, preference_learning, preferences};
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
) -> Result<bool, MemoryError> {
    orbist_trace::event!("advice.noted", "project": project.0.to_string());
    if subject.trim().is_empty()
        || evidence.trim().is_empty()
        || (kind == Advice::Preference && !preference_learning(home)?)
    {
        return Ok(false);
    }
    let mut known = observed(home, project, kind, subject)?;
    if !known.evidence.insert(evidence.to_owned()) {
        return Ok(false);
    }
    store(home, project, &known)?;
    Ok(true)
}

pub fn note_correction(
    home: &mut Coordinator,
    project: ProjectId,
    correction: &str,
    evidence: &str,
) -> Result<(), MemoryError> {
    orbist_trace::skip!("Delegates to note, which records the advice");
    note(home, project, Advice::Preference, correction, evidence)?;
    Ok(())
}

pub fn note_failure(
    home: &mut Coordinator,
    project: ProjectId,
    failure: &str,
    evidence: &str,
    reproducible: bool,
) -> Result<(), MemoryError> {
    orbist_trace::skip!("Delegates to note, which records the advice");
    if reproducible {
        note(home, project, Advice::Guard, failure, evidence)?;
    }
    Ok(())
}

pub fn correct(
    home: &mut Coordinator,
    project: ProjectId,
    interaction: &mut Interaction,
    correction: &str,
    evidence: &str,
) -> Result<(), MemoryError> {
    orbist_trace::skip!("Delegates to note, which records the advice");
    if note(home, project, Advice::Preference, correction, evidence)? {
        interaction.corrections.push(correction.to_owned());
    }
    Ok(())
}

pub fn dismiss(
    home: &mut Coordinator,
    project: ProjectId,
    kind: Advice,
    subject: &str,
) -> Result<(), MemoryError> {
    orbist_trace::event!("advice.dismissed", "project": project.0.to_string());
    let mut known = observed(home, project, kind, subject)?;
    if known.evidence == known.dismissed {
        return Ok(());
    }
    known.dismissed.clone_from(&known.evidence);
    store(home, project, &known)
}

pub fn suggestions(
    home: &Coordinator,
    project: ProjectId,
) -> Result<Vec<Suggestion>, ReplicaError> {
    orbist_trace::skip!("Read-only listing of advice suggestions");
    let (scope, lasting) = if preference_learning(home)? {
        (prefix(project), preferences(home, project)?)
    } else {
        (key(project, Advice::Guard, ""), Vec::new())
    };
    let known = journal::list::<Observed>(home, &scope)?;
    Ok(known
        .into_iter()
        .filter(|observed| {
            observed.evidence.len() >= REPEATS
                && !observed.evidence.is_subset(&observed.dismissed)
                && !(observed.kind == Advice::Preference
                    && lasting.binary_search(&observed.subject).is_ok())
        })
        .map(|observed| Suggestion {
            kind: observed.kind,
            subject: observed.subject,
            evidence: observed.evidence.into_iter().collect(),
        })
        .collect())
}
