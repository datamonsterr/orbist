use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{PeerIdentity, Refusal};
use serde::{Deserialize, Serialize};

use super::{SteerError, authorize, instruct, instructions};
use crate::journal;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Runbook {
    pub name: String,
    pub steps: String,
    pub enabled: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum MemoryError {
    #[error("no such runbook")]
    Unknown,
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

pub const BUILT_IN: [(&str, &str, &str, bool, bool); 18] = [
    (
        "Rigor levels",
        "shield",
        "What Quick, Default and Careful ask of a change",
        true,
        false,
    ),
    (
        "Delivery judgment",
        "send",
        "How crewmates judge checks and readiness to merge",
        true,
        false,
    ),
    (
        "Batched pull requests",
        "layers",
        "Merge approved changes as one batch",
        false,
        false,
    ),
    (
        "Pull request comments",
        "msg",
        "A crewmate answers comments until it merges",
        true,
        false,
    ),
    (
        "Testing rules",
        "check-circle",
        "Testing guidance for plans and code changes",
        true,
        false,
    ),
    (
        "Commit and PR naming",
        "tag",
        "Conventional names for commits and branches",
        true,
        false,
    ),
    (
        "Common workflows",
        "bars",
        "How to plan, build, fix and research",
        true,
        false,
    ),
    (
        "Casual projects",
        "heart",
        "Setting up small projects for fun",
        true,
        false,
    ),
    (
        "Heartbeat",
        "pulse",
        "A look over work that waits after 55 quiet minutes",
        true,
        false,
    ),
    (
        "Programs",
        "terminal",
        "Work a script can decide becomes a program",
        true,
        false,
    ),
    (
        "Computer cleanup",
        "trash",
        "Choose which leftovers to stop or delete",
        true,
        false,
    ),
    (
        "Outside work items",
        "link",
        "Tell the ticket how the work ended",
        true,
        false,
    ),
    (
        "Moving secrets in",
        "secrets",
        "Move secrets into Secrets, no agent sees a value",
        true,
        false,
    ),
    (
        "Moving from kunchenguid/firstmate",
        "next",
        "Bring projects and standing preferences over",
        true,
        false,
    ),
    (
        "Feedback",
        "chat",
        "Turns /feedback into an issue you review",
        true,
        false,
    ),
    (
        "Lessons",
        "book",
        "Guidance for learning and practising",
        true,
        false,
    ),
    (
        "Advanced architecture",
        "cpu",
        "Map a project and see what a change moves",
        false,
        true,
    ),
    (
        "Formal verification",
        "check",
        "Check each rule across many cases",
        false,
        true,
    ),
];

pub fn built_in_runbooks(home: &Coordinator) -> Result<Vec<Runbook>, ReplicaError> {
    orbist_trace::skip!("Read-only overlay of switches on the bundled guidance");
    BUILT_IN
        .iter()
        .map(|&(name, _, steps, enabled, _)| {
            Ok(
                journal::get(home, &runbook_key(ProjectId(0), name))?.unwrap_or_else(|| Runbook {
                    name: name.to_owned(),
                    steps: steps.to_owned(),
                    enabled,
                }),
            )
        })
        .collect()
}

fn lessons_key(project: ProjectId) -> String {
    format!("lessons/{}", project.0)
}

fn episodes_key(project: ProjectId) -> String {
    format!("episodes/{}", project.0)
}

fn runbook_prefix(project: ProjectId) -> String {
    format!("runbook/{}/", project.0)
}

fn runbook_key(project: ProjectId, name: &str) -> String {
    format!("{}{name}", runbook_prefix(project))
}

fn append(home: &mut Coordinator, key: String, entry: &str) -> Result<(), MemoryError> {
    let mut entries: Vec<String> = journal::get(home, &key)?.unwrap_or_default();
    entries.push(entry.to_owned());
    Ok(home.commit_with(None, &[journal::put(key, &entries)?])?)
}

fn save(home: &mut Coordinator, project: ProjectId, book: &Runbook) -> Result<(), MemoryError> {
    let change = journal::put(runbook_key(project, &book.name), book)?;
    Ok(home.commit_with(None, &[change])?)
}

fn load(home: &Coordinator, project: ProjectId, name: &str) -> Result<Runbook, MemoryError> {
    orbist_trace::skip!("Read-only lookup of saved or bundled guidance");
    if project == ProjectId(0)
        && let Some(book) = built_in_runbooks(home)?
            .into_iter()
            .find(|book| book.name == name)
    {
        return Ok(book);
    }
    journal::get(home, &runbook_key(project, name))?.ok_or(MemoryError::Unknown)
}

pub fn teach(home: &mut Coordinator, project: ProjectId, lesson: &str) -> Result<(), MemoryError> {
    append(home, lessons_key(project), lesson)
}

pub fn remember(
    home: &mut Coordinator,
    project: ProjectId,
    subject: &str,
    outcome: &str,
) -> Result<(), MemoryError> {
    append(home, episodes_key(project), &format!("{subject}:{outcome}"))
}

pub fn recall(home: &Coordinator, project: ProjectId) -> Result<Vec<String>, ReplicaError> {
    Ok(journal::get(home, &episodes_key(project))?.unwrap_or_default())
}

pub fn save_runbook(
    home: &mut Coordinator,
    project: ProjectId,
    name: &str,
    steps: &str,
) -> Result<(), MemoryError> {
    let book = Runbook {
        name: name.to_owned(),
        steps: steps.to_owned(),
        enabled: true,
    };
    save(home, project, &book)
}

pub fn copy_runbook(
    home: &mut Coordinator,
    from: ProjectId,
    name: &str,
    to: ProjectId,
) -> Result<(), MemoryError> {
    orbist_trace::event!("runbook.copy", "project":to.0);
    let mut book = load(home, from, name)?;
    if from == ProjectId(0) {
        book.name = format!("My {name}");
        if journal::get::<Runbook>(home, &runbook_key(to, &book.name))?.is_some() {
            return Err(Refusal::OutOfScope.into());
        }
    }
    save(home, to, &book)
}

pub fn enable_runbook(
    home: &mut Coordinator,
    project: ProjectId,
    name: &str,
    enabled: bool,
) -> Result<(), MemoryError> {
    let book = Runbook {
        enabled,
        ..load(home, project, name)?
    };
    save(home, project, &book)
}

pub fn applicable(home: &Coordinator, project: ProjectId) -> Result<Vec<String>, ReplicaError> {
    let mut known: Vec<String> = journal::get(home, &lessons_key(project))?.unwrap_or_default();
    let books = journal::list::<Runbook>(home, &runbook_prefix(project))?;
    known.extend(
        books
            .into_iter()
            .filter(|book| book.enabled)
            .map(|book| format!("{}: {}", book.name, book.steps)),
    );
    Ok(known)
}

pub fn shared_context(
    home: &Coordinator,
    peer: &PeerIdentity,
    target: NavigationTarget,
) -> Result<Vec<String>, SteerError> {
    authorize(home, peer)?;
    instructions(home, target).map_err(|_| Refusal::StorageUnavailable.into())
}

pub fn correct_context(
    home: &mut Coordinator,
    peer: &PeerIdentity,
    target: NavigationTarget,
    seen: usize,
    correction: &str,
) -> Result<(), SteerError> {
    if shared_context(home, peer, target)?.len() != seen {
        return Err(SteerError::Stale);
    }
    Ok(instruct(home, target, correction)?)
}
