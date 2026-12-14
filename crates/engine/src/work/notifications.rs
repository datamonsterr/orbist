use orbist_domain::projects::NavigationTarget;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{PeerIdentity, Refusal};
use serde::{Deserialize, Serialize};

use super::{select, selected};
use crate::journal;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoticeState {
    Open,
    Answered,
    Removed,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Location {
    target: Option<NavigationTarget>,
    path: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Trail {
    path: Vec<String>,
    back: Vec<Location>,
    notice: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Link<'a> {
    pub target: NavigationTarget,
    pub task: &'a str,
    pub notice: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PublishError {
    #[error("the notice does not come from the pinned home")]
    Foreign,
    #[error(transparent)]
    Refused(#[from] Refusal),
}

pub(super) fn notice_key(id: &str) -> String {
    format!("notice/{id}")
}

fn trail_key(principal: &str) -> String {
    format!("trail/{principal}")
}

fn trail(home: &Coordinator, principal: &str) -> Result<Trail, ReplicaError> {
    Ok(journal::get(home, &trail_key(principal))?.unwrap_or_default())
}

fn save<V: Serialize>(home: &mut Coordinator, key: String, value: &V) -> Result<(), Refusal> {
    let change = journal::put(key, value).map_err(|_| Refusal::StorageUnavailable)?;
    home.commit_with(None, &[change])
}

fn update(
    home: &mut Coordinator,
    principal: &str,
    change: impl FnOnce(&mut Trail),
) -> Result<(), Refusal> {
    let mut current = trail(home, principal).map_err(|_| Refusal::StorageUnavailable)?;
    change(&mut current);
    save(home, trail_key(principal), &current)
}

pub fn publish(
    home: &mut Coordinator,
    origin: &PeerIdentity,
    id: &str,
) -> Result<(), PublishError> {
    if origin != home.identity() {
        return Err(PublishError::Foreign);
    }
    Ok(save(home, notice_key(id), &NoticeState::Open)?)
}

pub fn settle_notice(home: &mut Coordinator, id: &str, state: NoticeState) -> Result<(), Refusal> {
    save(home, notice_key(id), &state)
}

pub fn notice_state(home: &Coordinator, id: &str) -> Result<Option<NoticeState>, ReplicaError> {
    journal::get(home, &notice_key(id))
}

pub fn choose(
    home: &mut Coordinator,
    principal: &str,
    target: NavigationTarget,
) -> Result<(), Refusal> {
    select(home, principal, target)?;
    update(home, principal, |trail| trail.path.clear())
}

pub fn compose(
    home: &mut Coordinator,
    principal: &str,
    target: NavigationTarget,
) -> Result<(), Refusal> {
    let current = selected(home, principal).map_err(|_| Refusal::StorageUnavailable)?;
    if current != Some(target) {
        return Ok(());
    }
    update(home, principal, |trail| {
        trail.path = vec!["composer".to_owned()];
    })
}

pub fn follow(home: &mut Coordinator, principal: &str, link: &Link<'_>) -> Result<(), Refusal> {
    let state = notice_state(home, link.notice).map_err(|_| Refusal::StorageUnavailable)?;
    let explanation = match state {
        Some(NoticeState::Open) => None,
        Some(NoticeState::Answered) => Some("answered"),
        Some(NoticeState::Removed) | None => Some("unavailable"),
    };
    if let Some(explanation) = explanation {
        return update(home, principal, |trail| {
            trail.notice = Some(explanation.to_owned());
        });
    }
    let from = selected(home, principal).map_err(|_| Refusal::StorageUnavailable)?;
    select(home, principal, link.target)?;
    update(home, principal, |trail| {
        let path = std::mem::replace(
            &mut trail.path,
            vec![link.task.to_owned(), link.notice.to_owned()],
        );
        trail.back.push(Location { target: from, path });
        trail.notice = None;
    })
}

pub fn back(home: &mut Coordinator, principal: &str) -> Result<(), Refusal> {
    let mut current = trail(home, principal).map_err(|_| Refusal::StorageUnavailable)?;
    let Some(location) = current.back.pop() else {
        return Ok(());
    };
    if let Some(target) = location.target {
        select(home, principal, target)?;
    }
    current.path = location.path;
    save(home, trail_key(principal), &current)
}

pub fn path(home: &Coordinator, principal: &str) -> Result<Vec<String>, ReplicaError> {
    Ok(trail(home, principal)?.path)
}

pub fn notice(home: &Coordinator, principal: &str) -> Result<Option<String>, ReplicaError> {
    Ok(trail(home, principal)?.notice)
}
