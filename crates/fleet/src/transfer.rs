use base64::{Engine as _, engine::general_purpose::STANDARD};
use orbist_domain::tasks::AttemptRef;
use orbist_protocol::{
    NodeKey, Refusal,
    workload::{Order, Transfer},
};
use orbist_remote::handoff::{HandoffManifest, SensitivePathPolicy, safe_path};
use orbist_store::{Change, Scope};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Coordinator, ReplicaError, durable::put};

pub(crate) const PREFIX: &str = "task-handoff/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    Probe,
    Export(Vec<String>),
    Preview,
    Import,
    Fetch(u32),
    Deliver { index: u32, base64: String },
    Restored,
    Finished,
    Blocked(String),
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Move {
    pub id: String,
    pub source: AttemptRef,
    pub from: NodeKey,
    pub successor: Order,
    pub stage: Stage,
    pub manifest: Option<Box<HandoffManifest>>,
    pub changes: Vec<String>,
    pub revision: String,
}

fn denied<T>() -> Result<T, Refusal> {
    orbist_trace::skip!("Pure refusal constructor");
    Err(Refusal::OutOfScope)
}

fn blocked_message(reason: &str, source: bool) -> &'static str {
    orbist_trace::skip!("Maps untrusted refusal codes to fixed user-facing messages");
    match reason {
        "submodule" => "Moves cannot transfer Git submodules or gitlinks.",
        "unsupported_workspace" => "Select a supported Git worktree. Folder-only work stays local.",
        "filtered_content" => "Moves cannot run Git filters, including Git LFS.",
        "sensitive_path_blocked" => "Remove sensitive paths before moving this task.",
        "no_common_ancestor" => "Fetch the shared project history on the destination first.",
        _ if source => "Source export failed. Check the Git checkout and exclusions.",
        _ => "Destination could not verify the import. Check its project, storage and permissions.",
    }
}

impl Move {
    pub fn list(home: &Coordinator) -> Result<Vec<Self>, ReplicaError> {
        orbist_trace::skip!("Read-only move listing");
        home.records(Scope::Moves)?
            .into_iter()
            .filter(|r| r.key.starts_with(PREFIX))
            .map(|r| serde_json::from_value(r.value).map_err(Into::into))
            .collect()
    }

    pub fn change(&self) -> Result<Change, ReplicaError> {
        orbist_trace::skip!("Pure change builder; the move transitions record what they save");
        put(Scope::Moves, &format!("{PREFIX}{}", self.id), self, 0)
    }

    pub fn save(&self, home: &mut Coordinator) -> Result<(), Refusal> {
        orbist_trace::event!("transfer.move_saved", "move": self.id.clone());
        let change = self.change().map_err(|_| Refusal::StorageUnavailable)?;
        home.commit_with(None, &[change])
    }

    #[must_use]
    pub fn open(&self) -> bool {
        orbist_trace::skip!("Pure open stage predicate");
        !matches!(self.stage, Stage::Finished | Stage::Cancelled)
    }

    fn manifest(&self) -> Result<&HandoffManifest, Refusal> {
        orbist_trace::skip!("Read-only manifest accessor");
        self.manifest.as_deref().ok_or(Refusal::OutOfScope)
    }

    fn verify_chunk(&self, index: u32, base64: &str) -> Result<(), Refusal> {
        orbist_trace::skip!(
            "Chunk verification whose refusal is returned and recorded by accept; chunk bytes are not traced"
        );
        let manifest = self.manifest()?;
        let i = usize::try_from(index).map_err(|_| Refusal::OutOfScope)?;
        let expected = manifest.chunk_sha256.get(i).ok_or(Refusal::OutOfScope)?;
        let len = manifest.chunk_len(i);
        if base64.len() != len.div_ceil(3) * 4 {
            return denied();
        }
        let bytes = STANDARD.decode(base64).map_err(|_| Refusal::OutOfScope)?;
        if bytes.len() != len || crate::checkpoint::hex(&Sha256::digest(&bytes)) != *expected {
            return denied();
        }
        Ok(())
    }

    fn accept(&mut self, peer: &NodeKey, message: &Transfer) -> Result<(), Refusal> {
        orbist_trace::event!("transfer.accepted", "move": self.id.clone());
        let source = peer == &self.from;
        let target = peer == &self.successor.worker;
        if !source && !target {
            return denied();
        }
        if !self.open() || matches!(self.stage, Stage::Blocked(_) | Stage::Restored) {
            return Ok(());
        }
        match message {
            Transfer::Have { commits, .. } if target => {
                if matches!(self.stage, Stage::Probe) {
                    if commits.len() > orbist_remote::handoff::MAX_DESTINATION_HAVES
                        || commits.iter().any(|id| {
                            !matches!(id.len(), 40 | 64)
                                || !id.bytes().all(|b| b.is_ascii_hexdigit())
                        })
                    {
                        return denied();
                    }
                    self.stage = Stage::Export(commits.clone());
                }
            }
            Transfer::Manifest { manifest, changes } if source => {
                if let Some(known) = &self.manifest {
                    if known != manifest || &self.changes != changes {
                        return denied();
                    }
                    return Ok(());
                }
                manifest.validate().map_err(|_| Refusal::OutOfScope)?;
                let policy = SensitivePathPolicy::default();
                if !matches!(self.stage, Stage::Export(_))
                    || !manifest.transcript.lines.is_empty()
                    || changes.len() > 256
                    || changes.iter().any(|p| {
                        p.len() > 768
                            || !safe_path(p)
                            || policy.blocks(p)
                            || p.chars().any(char::is_control)
                    })
                {
                    return denied();
                }
                self.manifest = Some(manifest.clone());
                self.changes.clone_from(changes);
                self.stage = Stage::Preview;
            }
            Transfer::Fetch { index, .. } if target => {
                if !matches!(
                    self.stage,
                    Stage::Import | Stage::Fetch(_) | Stage::Deliver { .. }
                ) || usize::try_from(*index).map_or(true, |i| {
                    i >= self.manifest.as_ref().map_or(0, |m| m.chunk_count())
                }) {
                    return denied();
                }
                if !matches!(self.stage,Stage::Deliver{index:sent,..} if sent==*index) {
                    self.stage = Stage::Fetch(*index);
                }
            }
            Transfer::Chunk { index, base64, .. } if source => {
                if self.stage == Stage::Fetch(*index) {
                    self.verify_chunk(*index, base64)?;
                    self.stage = Stage::Deliver {
                        index: *index,
                        base64: base64.clone(),
                    };
                }
            }
            Transfer::Restored { sha256, .. } if target => {
                if !matches!(
                    self.stage,
                    Stage::Import | Stage::Fetch(_) | Stage::Deliver { .. }
                ) || *sha256 != self.manifest()?.pack_sha256
                {
                    return denied();
                }
                self.stage = Stage::Restored;
            }
            Transfer::Blocked { reason, busy, .. } => {
                self.stage = Stage::Blocked(if source || busy.is_empty() {
                    blocked_message(reason, source).into()
                } else {
                    format!(
                        "Destination checkout is in use by {}. Wait for those runs to finish, then move again.",
                        busy.join(", ")
                    )
                });
            }
            _ => return denied(),
        }
        Ok(())
    }

    fn outbound(&self, peer: &NodeKey) -> Option<Transfer> {
        orbist_trace::skip!("Frequent poll step that selects the next outbound transfer message");
        let source = peer == &self.from;
        let target = peer == &self.successor.worker;
        let id = self.id.clone();
        match &self.stage {
            Stage::Probe if target => Some(Transfer::Probe {
                id,
                profile: self.successor.profile.clone(),
            }),
            Stage::Export(commits) if source => Some(Transfer::Export {
                id,
                source: self.source.clone(),
                commits: commits.clone(),
            }),
            Stage::Import if target => Some(Transfer::Import {
                attempt: self.successor.attempt.clone(),
                profile: self.successor.profile.clone(),
                manifest: self.manifest.clone()?,
            }),
            Stage::Fetch(index) if source => Some(Transfer::Fetch { id, index: *index }),
            Stage::Deliver { index, base64 } if target => Some(Transfer::Chunk {
                id,
                index: *index,
                base64: base64.clone(),
            }),
            _ => None,
        }
    }
}

#[must_use]
pub fn reply_id(message: &Transfer) -> Option<&str> {
    orbist_trace::skip!("Pure reply id extraction");
    match message {
        Transfer::Manifest { manifest, .. } => Some(&manifest.handoff_id),
        Transfer::Chunk { id, .. }
        | Transfer::Fetch { id, .. }
        | Transfer::Have { id, .. }
        | Transfer::Restored { id, .. }
        | Transfer::Blocked { id, .. } => Some(id),
        _ => None,
    }
}

pub(crate) fn exchange(
    home: &mut Coordinator,
    peer: &NodeKey,
    incoming: Option<&Transfer>,
) -> Result<Option<Transfer>, Refusal> {
    orbist_trace::event!("transfer.exchange", "node": peer.0.clone(), "incoming": incoming.is_some());
    let mut moves = Move::list(home).map_err(|_| Refusal::StorageUnavailable)?;
    if let Some(message) = incoming {
        let id = reply_id(message).ok_or(Refusal::OutOfScope)?;
        let active = moves
            .iter_mut()
            .find(|m| m.id == id)
            .ok_or(Refusal::OutOfScope)?;
        let before = active.stage.clone();
        active.accept(peer, message)?;
        if active.stage != before {
            active.save(home)?;
        }
        return Ok(Some(Transfer::Confirmed { id: id.to_owned() }));
    }
    Ok(moves.iter().find_map(|m| m.outbound(peer)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbist_domain::tasks::{AttemptId, TaskId};
    use orbist_protocol::workload::Profile;

    fn importing() -> Move {
        let attempt = AttemptRef {
            task_id: TaskId("ORB-7".into()),
            attempt_id: AttemptId("1".into()),
        };
        Move {
            id: "move".into(),
            source: attempt.clone(),
            from: NodeKey("source".into()),
            successor: Order {
                attempt,
                origin: "first-mate".into(),
                worker: NodeKey("target".into()),
                profile: Profile {
                    project: 1,
                    repository: "repo".into(),
                    revision: 1,
                    driver: "codex".into(),
                    account: "a".into(),
                    grants: vec![],
                },
                prompt: String::new(),
                instructions: vec![],
                limits: None,
                handoff: None,
            },
            stage: Stage::Import,
            manifest: None,
            changes: vec![],
            revision: String::new(),
        }
    }

    #[test]
    fn a_busy_destination_names_the_runs_holding_its_checkout() -> Result<(), Refusal> {
        let old = r#"{"op":"blocked","id":"move","reason":"workspace_busy"}"#;
        let parsed: Transfer = serde_json::from_str(old).map_err(|_| Refusal::OutOfScope)?;
        assert_eq!(
            serde_json::to_string(&parsed).map_err(|_| Refusal::OutOfScope)?,
            old
        );
        let target = NodeKey("target".into());
        let mut plain = importing();
        plain.accept(&target, &parsed)?;
        assert_eq!(
            plain.stage,
            Stage::Blocked(
                "Destination could not verify the import. Check its project, storage and permissions."
                    .into()
            )
        );
        let mut busy = importing();
        busy.accept(
            &target,
            &Transfer::Blocked {
                id: "move".into(),
                reason: "workspace_busy".into(),
                busy: vec!["ORB-3/1".into(), "ORB-4/2".into()],
            },
        )?;
        assert_eq!(
            busy.stage,
            Stage::Blocked(
                "Destination checkout is in use by ORB-3/1, ORB-4/2. Wait for those runs to finish, then move again."
                    .into()
            )
        );
        Ok(())
    }
}
