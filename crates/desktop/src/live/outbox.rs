#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt as _;
use std::{
    fs,
    io::{self, Write as _},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use orbist_protocol::{Command, LocalRequest};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Pending {
    pub key: String,
    pub request: LocalRequest,
    pub draft: Option<(String, String)>,
    #[serde(default)]
    pub failed: bool,
}

impl Pending {
    pub(super) fn sent(&self) -> LocalRequest {
        match &self.request {
            request if slot(request).is_some() => request.clone(),
            request => LocalRequest::Keyed {
                key: self.key.clone(),
                request: Box::new(request.clone()),
            },
        }
    }
}

impl Pending {
    pub(super) fn words(&self) -> String {
        orbist_trace::skip!("Displays unsent text only to the user");
        if let Some((_, text)) = &self.draft {
            return text.clone();
        }
        match &self.request {
            LocalRequest::SteerRun { message, .. } => message.clone(),
            LocalRequest::Submit(Command::SaveDraft { text, .. }) => text.clone(),
            LocalRequest::Answer { answer, .. } | LocalRequest::Decide { answer, .. } => {
                answer.clone()
            }
            LocalRequest::AddProject { goal, .. } => goal.clone(),
            request => serde_json::to_string(request).unwrap_or_default(),
        }
    }
}

fn slot(request: &LocalRequest) -> Option<String> {
    match request {
        LocalRequest::Submit(Command::SaveDraft { target, .. }) => {
            Some(format!("draft/{}", target.conversation().0))
        }
        LocalRequest::Select { .. } => Some("view".to_owned()),
        LocalRequest::DecideDesktop { request, .. } => Some(format!("desktop/{}", request.id)),
        LocalRequest::InvitePhone => Some("invite".to_owned()),
        _ => None,
    }
}

pub(super) struct Outbox {
    path: PathBuf,
    pending: Vec<Pending>,
    queued: u64,
    closed: bool,
}

impl Outbox {
    pub(super) fn load(path: PathBuf) -> io::Result<Self> {
        orbist_trace::skip!(
            "Startup propagates unreadable outboxes without logging their contents"
        );
        let pending = match fs::read(&path) {
            Ok(saved) => serde_json::from_slice(&saved)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        Ok(Self {
            path,
            pending,
            queued: 0,
            closed: false,
        })
    }

    pub(super) fn push(
        &mut self,
        request: LocalRequest,
        draft: Option<(String, String)>,
    ) -> io::Result<()> {
        orbist_trace::skip!("The link records outbox failures without private drafts");
        let mut staged = self.pending.clone();
        if let Some(replaced) = slot(&request) {
            staged.retain(|pending| slot(&pending.request).as_ref() != Some(&replaced));
        }
        let queued = self.queued + 1;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        staged.push(Pending {
            key: format!("{now}-{queued}"),
            request,
            draft,
            failed: false,
        });
        self.save(staged)?;
        self.queued = queued;
        Ok(())
    }

    pub(super) fn steering(&self, task: &str) -> bool {
        orbist_trace::skip!("Read-only pending status for the task record");
        self.pending.iter().any(|p| {
            !p.failed && matches!(&p.request, LocalRequest::SteerRun { task: id, .. } if id == task)
        })
    }

    pub(super) fn first(&self) -> Option<Pending> {
        self.pending.iter().find(|pending| !pending.failed).cloned()
    }

    pub(super) fn failed(&self) -> Option<Pending> {
        self.pending.iter().find(|pending| pending.failed).cloned()
    }

    pub(super) fn mark(&mut self, key: &str, failed: bool) -> io::Result<()> {
        orbist_trace::skip!("Link records failed queue updates");
        let mut staged = self.pending.clone();
        for pending in &mut staged {
            if pending.key == key {
                pending.failed = failed;
            }
        }
        self.save(staged)
    }

    pub(super) fn remove(&mut self, key: &str) -> io::Result<()> {
        orbist_trace::skip!("Link records failed queue removal");
        let mut staged = self.pending.clone();
        staged.retain(|pending| pending.key != key);
        self.save(staged)
    }

    pub(super) fn close(&mut self) {
        self.closed = true;
    }

    fn save(&mut self, staged: Vec<Pending>) -> io::Result<()> {
        orbist_trace::skip!("Link reports write errors without exposing pending work");
        if self.closed {
            return Err(io::Error::other("Outbox closed"));
        }
        let next = self.path.with_extension("next");
        let mut options = fs::OpenOptions::new();
        options.create(true).truncate(true).write(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&next)?;
        file.write_all(&serde_json::to_vec(&staged)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(next, &self.path)?;
        // Rename committed the new queue. A directory sync error cannot roll it back.
        #[cfg(unix)]
        if let Some(parent) = self.path.parent()
            && let Err(error) = fs::File::open(parent).and_then(|dir| dir.sync_all())
        {
            orbist_trace::event!("desktop.outbox_sync_failed", "kind": error.kind().to_string());
        }
        self.pending = staged;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_writes_keep_the_previous_queue_and_key() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("outbox.json");
        let next = path.with_extension("next");
        let mut queue = Outbox::load(path.clone())?;
        let add = || LocalRequest::AddProject {
            folder: "/a".into(),
            goal: "test".into(),
        };
        queue.push(add(), None)?;
        let key = queue.pending[0].key.clone();
        for failed in [false, true] {
            fs::create_dir(&next)?;
            assert!(queue.mark(&key, !failed).is_err());
            assert!(queue.remove(&key).is_err());
            assert!(queue.push(add(), None).is_err());
            for state in [&queue, &Outbox::load(path.clone())?] {
                assert_eq!(state.pending.len(), 1);
                assert_eq!(state.pending[0].failed, failed);
                assert_eq!(state.pending[0].key, key);
            }
            fs::remove_dir(&next)?;
            queue.mark(&key, !failed)?;
            queue = Outbox::load(path.clone())?;
        }
        queue.remove(&key)?;
        assert!(Outbox::load(path.clone())?.pending.is_empty());
        fs::write(&path, b"invalid")?;
        assert!(Outbox::load(path).is_err());
        Ok(())
    }
}
