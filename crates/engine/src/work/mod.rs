use orbist_domain::projects::NavigationTarget;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{Capture, Command, Refusal};
use orbist_store::{Change, Record, Scope};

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
    #[error("task intake is not wired yet")]
    Closed,
    #[error(transparent)]
    Refused(#[from] Refusal),
}

pub fn submit(home: &mut Coordinator, command: Command) -> Result<(), SubmitError> {
    match command {
        Command::SaveDraft { target, text } => save_draft(home, target, &text),
        Command::Ask {
            target, capture, ..
        } => {
            let (text, problem) = match capture {
                Capture::Typed(text) | Capture::Spoken(text) => (text, Unusable::Empty),
                Capture::Silence => (String::new(), Unusable::Silence),
                Capture::FailedTranscription { partial } => {
                    let usable = SubmitError::Unusable(Unusable::Transcription);
                    if !partial.trim().is_empty() {
                        save_draft(home, target, &partial)?;
                    }
                    return Err(usable);
                }
            };
            if text.trim().is_empty() {
                return Err(SubmitError::Unusable(problem));
            }
            save_draft(home, target, &text)?;
            Err(SubmitError::Closed)
        }
    }
}

pub fn draft(home: &Coordinator, target: NavigationTarget) -> Result<Option<String>, ReplicaError> {
    let key = draft_key(target);
    home.records(Scope::Engine)?
        .into_iter()
        .find(|record| record.key == key)
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .transpose()
}

fn save_draft(
    home: &mut Coordinator,
    target: NavigationTarget,
    text: &str,
) -> Result<(), SubmitError> {
    let record = Record {
        scope: Scope::Engine,
        key: draft_key(target),
        updated_at: 0,
        value: text.into(),
    };
    Ok(home.commit_with(None, &[Change::Put(record)])?)
}

fn draft_key(target: NavigationTarget) -> String {
    match target {
        NavigationTarget::Global => "draft/global".to_owned(),
        NavigationTarget::Project(project) => format!("draft/project/{}", project.0),
    }
}
