use orbist_domain::{projects::NavigationTarget, tasks::TaskId};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{Capture, Command, Refusal, RequestId};
use orbist_store::Change;
use serde::{Deserialize, Serialize};

use crate::journal;

const SEQUENCE: &str = "sequence/task";

fn default_workspace() -> String {
    orbist_trace::skip!("Pure serde default for legacy tasks and turns");
    "default".to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unusable {
    Empty,
    Silence,
    Transcription,
}

#[derive(Debug, thiserror::Error)]
pub enum SubmitError {
    #[error("the ask is unusable: {0:?}")]
    Unusable(Unusable),
    #[error("the request id already names another command")]
    Reused,
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnKind {
    Typed,
    Recorded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub target: NavigationTarget,
    pub input: String,
    #[serde(default = "default_workspace")]
    pub workspace: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub kind: TurnKind,
    pub text: String,
    pub task: TaskId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received_at_ms: Option<u64>,
    #[serde(default = "default_workspace")]
    pub workspace: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub task: TaskId,
    pub revision: u64,
}

#[derive(Serialize, Deserialize)]
struct Accepted {
    command: Command,
    receipt: Receipt,
}

struct Ask<'a> {
    principal: &'a str,
    request: &'a RequestId,
    target: NavigationTarget,
}

pub fn receipt_exists(
    home: &Coordinator,
    principal: &str,
    request: &RequestId,
) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only check for an existing durable intake receipt");
    let receipt_key = format!("receipt/{principal}/{}", request.0);
    Ok(journal::get::<Accepted>(home, &receipt_key)?.is_some())
}

pub fn submit(
    home: &mut Coordinator,
    principal: &str,
    command: &Command,
) -> Result<Option<Receipt>, SubmitError> {
    orbist_trace::skip!("submit delegates to submit_at without a live timestamp");
    submit_at(home, principal, command, None)
}

pub fn submit_at(
    home: &mut Coordinator,
    principal: &str,
    command: &Command,
    received_at_ms: Option<u64>,
) -> Result<Option<Receipt>, SubmitError> {
    orbist_trace::skip!("accept records chat.user or task.rejected for submitted asks");
    match command {
        Command::SaveDraft { target, text } => {
            save_draft(home, *target, text)?;
            Ok(None)
        }
        Command::Ask {
            request,
            target,
            capture,
        } => {
            let ask = Ask {
                principal,
                request,
                target: *target,
            };
            let (kind, text, problem) = match capture {
                Capture::Typed(text) => (TurnKind::Typed, text, Unusable::Empty),
                Capture::Spoken(text) => (TurnKind::Recorded, text, Unusable::Empty),
                Capture::Silence => {
                    orbist_trace::event!(
                        "task.rejected",
                        "conversation": ask.target.conversation().0,
                        "reason": "silence",
                    );
                    return Err(SubmitError::Unusable(Unusable::Silence));
                }
                Capture::FailedTranscription { partial } => {
                    if !partial.trim().is_empty() {
                        save_draft(home, ask.target, partial)?;
                    }
                    orbist_trace::event!(
                        "task.rejected",
                        "conversation": ask.target.conversation().0,
                        "reason": "transcription",
                    );
                    return Err(SubmitError::Unusable(Unusable::Transcription));
                }
            };
            if text.trim().is_empty() {
                orbist_trace::event!(
                    "task.rejected",
                    "conversation": ask.target.conversation().0,
                    "reason": "empty",
                );
                return Err(SubmitError::Unusable(problem));
            }
            accept(home, &ask, kind, text, command, received_at_ms).map(Some)
        }
    }
}

fn accept(
    home: &mut Coordinator,
    ask: &Ask<'_>,
    kind: TurnKind,
    text: &str,
    command: &Command,
    received_at_ms: Option<u64>,
) -> Result<Receipt, SubmitError> {
    let receipt_key = format!("receipt/{}/{}", ask.principal, ask.request.0);
    if let Some(accepted) = journal::get::<Accepted>(home, &receipt_key)? {
        return if accepted.command == *command {
            Ok(accepted.receipt)
        } else {
            orbist_trace::event!(
                "task.rejected",
                "conversation": ask.target.conversation().0,
                "reason": "reused",
            );
            Err(SubmitError::Reused)
        };
    }
    let number = journal::get::<u64>(home, SEQUENCE)?.unwrap_or_default() + 1;
    let workspace = super::active_workspace(home)?;
    let task = Task {
        id: TaskId(format!("t{number}")),
        target: ask.target,
        input: text.to_owned(),
        workspace: workspace.clone(),
    };
    let turn = Turn {
        kind,
        text: text.to_owned(),
        task: task.id.clone(),
        received_at_ms,
        workspace,
    };
    let receipt = Receipt {
        task: task.id.clone(),
        revision: number,
    };
    let accepted = Accepted {
        command: command.clone(),
        receipt: receipt.clone(),
    };
    let conversation = ask.target.conversation().0;
    home.commit_with(
        None,
        &[
            journal::put(SEQUENCE.to_owned(), &number)?,
            journal::put(format!("task/{number:020}"), &task)?,
            journal::put(format!("turn/{conversation}/{number:020}"), &turn)?,
            super::definition(
                home,
                &task.id,
                text.trim().lines().next().unwrap_or_default(),
                false,
            )?,
            journal::put(receipt_key, &accepted)?,
            journal::delete(draft_key(ask.target)),
        ],
    )?;
    orbist_trace::event!(
        "chat.user",
        "task": task.id.0,
        "conversation": conversation,
        "kind": match kind {
            TurnKind::Typed => "typed",
            TurnKind::Recorded => "spoken",
        },
        "principal": ask.principal,
        "revision": number,
        "text": text,
    );
    Ok(receipt)
}

pub(super) fn queued_task(
    home: &Coordinator,
    id: &TaskId,
    target: NavigationTarget,
    input: &str,
) -> Result<Vec<Change>, ReplicaError> {
    orbist_trace::skip!("Internal task queue helper; caller records the assignment");
    let number = journal::get::<u64>(home, SEQUENCE)?.unwrap_or_default() + 1;
    let task = Task {
        id: id.clone(),
        target,
        input: input.to_owned(),
        workspace: super::active_workspace(home)?,
    };
    Ok(vec![
        journal::put(SEQUENCE.to_owned(), &number)?,
        journal::put(format!("task/{number:020}"), &task)?,
    ])
}

pub fn draft(home: &Coordinator, target: NavigationTarget) -> Result<Option<String>, ReplicaError> {
    journal::get(home, &draft_key(target))
}

pub fn tasks(home: &Coordinator, target: NavigationTarget) -> Result<Vec<Task>, ReplicaError> {
    orbist_trace::skip!("Read-only listing of workspace-scoped tasks for a target");
    let workspace = super::active_workspace(home)?;
    let mut tasks = journal::list::<Task>(home, "task/")?;
    tasks.retain(|task| {
        task.target == target && (target != NavigationTarget::Global || task.workspace == workspace)
    });
    Ok(tasks)
}

pub fn history(home: &Coordinator, target: NavigationTarget) -> Result<Vec<Turn>, ReplicaError> {
    orbist_trace::skip!("Read-only listing of workspace-scoped conversation turns");
    let workspace = super::active_workspace(home)?;
    let mut turns: Vec<Turn> = journal::list(home, &format!("turn/{}/", target.conversation().0))?;
    if target == NavigationTarget::Global {
        turns.retain(|turn| turn.workspace == workspace);
    }
    Ok(turns)
}

pub fn turns_for_targets(
    home: &Coordinator,
    targets: &[NavigationTarget],
) -> Result<Vec<Turn>, ReplicaError> {
    orbist_trace::skip!("Read-only single-pass lookup of conversation turns for selected targets");
    let workspace = super::active_workspace(home)?;
    match targets {
        [] => Ok(Vec::new()),
        [target] => {
            let prefix = format!("turn/{}/", target.conversation().0);
            let mut turns: Vec<Turn> = home
                .records_with_prefix(orbist_store::Scope::Engine, &prefix)?
                .into_iter()
                .map(|record| serde_json::from_value::<Turn>(record.value))
                .collect::<Result<Vec<Turn>, _>>()?;
            if *target == NavigationTarget::Global {
                turns.retain(|turn| turn.workspace == workspace);
            }
            Ok(turns)
        }
        _ => {
            let prefixes: Vec<String> = targets
                .iter()
                .map(|target| format!("turn/{}/", target.conversation().0))
                .collect();
            let mut turns = Vec::new();
            for record in home.records_with_prefix(orbist_store::Scope::Engine, "turn/")? {
                if prefixes.iter().any(|prefix| record.key.starts_with(prefix)) {
                    let turn: Turn = serde_json::from_value(record.value)?;
                    if !record.key.starts_with("turn/global/") || turn.workspace == workspace {
                        turns.push(turn);
                    }
                }
            }
            Ok(turns)
        }
    }
}

fn save_draft(
    home: &mut Coordinator,
    target: NavigationTarget,
    text: &str,
) -> Result<(), SubmitError> {
    let changes: [Change; 1] = [journal::put(draft_key(target), &text)?];
    Ok(home.commit_with(None, &changes)?)
}

fn draft_key(target: NavigationTarget) -> String {
    format!("draft/{}", target.conversation().0)
}

#[cfg(test)]
mod tests {
    use orbist_domain::{projects::ProjectId, tasks::TaskId};
    use orbist_fleet::Coordinator;
    use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
    use orbist_store::Store;

    use super::*;

    fn test_home() -> (tempfile::TempDir, Coordinator) {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("orbist.redb")).unwrap();
        let identity = PeerIdentity {
            node_key: NodeKey("node-1".to_owned()),
            tailnet_id: TailnetId("tailnet-1".to_owned()),
            device_name: "host".to_owned(),
        };
        (
            folder,
            Coordinator::restore(identity, ([100, 64, 0, 1], 4100).into(), store).unwrap(),
        )
    }

    #[test]
    fn delegation_requires_definition() {
        use crate::{
            desktop::fleet::delegate,
            work::{criteria, finish_verified, record_check},
        };

        let (_folder, mut home) = test_home();
        let mut ask = |name: &str| {
            submit(
                &mut home,
                "captain",
                &Command::Ask {
                    request: RequestId(name.into()),
                    target: NavigationTarget::Global,
                    capture: Capture::Typed(name.into()),
                },
            )
            .unwrap()
            .unwrap()
            .task
        };
        let parent = ask("parent");
        let child = ask("child");
        let title = ask("No automated check");
        assert_eq!(criteria(&home, &child).unwrap(), ["child"]);
        assert!(delegate(&mut home, &parent.0, &child.0, "  ").is_err());
        delegate(&mut home, &parent.0, &child.0, "No automated check").unwrap();
        assert_eq!(criteria(&home, &child).unwrap(), ["No automated check"]);
        let legacy = TaskId("legacy".into());
        record_check(&mut home, &legacy, "passed").unwrap();
        assert_eq!(
            finish_verified(&mut home, &[parent, title, legacy, child.clone()]).unwrap(),
            [child]
        );
    }
    #[test]
    fn turns_for_targets_reads_scoped_turns_and_fails_on_corrupt_matching_turn() {
        let (_folder, mut home) = test_home();
        let p1 = NavigationTarget::Project(ProjectId(1));
        let p2 = NavigationTarget::Project(ProjectId(2));
        let turn_1 = Turn {
            kind: TurnKind::Typed,
            task: TaskId("t1".to_owned()),
            text: "one".to_owned(),
            received_at_ms: Some(10),
            workspace: "default".to_owned(),
        };
        let turn_2 = Turn {
            kind: TurnKind::Typed,
            task: TaskId("t2".to_owned()),
            text: "two".to_owned(),
            received_at_ms: Some(20),
            workspace: "default".to_owned(),
        };
        let prefix_1 = format!("turn/{}/", p1.conversation().0);
        let prefix_2 = format!("turn/{}/", p2.conversation().0);
        home.commit_with(
            None,
            &[
                journal::put(format!("{prefix_1}0001"), &turn_1).unwrap(),
                journal::put(format!("{prefix_2}0001"), &turn_2).unwrap(),
                journal::put(format!("{prefix_2}0002"), &"corrupt").unwrap(),
            ],
        )
        .unwrap();

        assert_eq!(turns_for_targets(&home, &[]).unwrap(), Vec::new());
        assert_eq!(turns_for_targets(&home, &[p1]).unwrap(), vec![turn_1]);
        assert!(turns_for_targets(&home, &[p2]).is_err());
        assert!(turns_for_targets(&home, &[p1, p2]).is_err());
    }
}
