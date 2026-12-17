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
    pub(super) fn load(path: PathBuf) -> Self {
        let pending = match fs::read(&path) {
            Ok(saved) => serde_json::from_slice(&saved).unwrap_or_else(|error| {
                eprintln!("Cannot read the writes left to send: {error}");
                fs::rename(&path, path.with_extension("unread")).ok();
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        Self {
            path,
            pending,
            queued: 0,
            closed: false,
        }
    }

    pub(super) fn push(&mut self, request: LocalRequest, draft: Option<(String, String)>) {
        if let Some(replaced) = slot(&request) {
            self.pending
                .retain(|pending| slot(&pending.request).as_ref() != Some(&replaced));
        }
        self.queued += 1;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        self.pending.push(Pending {
            key: format!("{now}-{}", self.queued),
            request,
            draft,
            failed: false,
        });
        self.save();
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

    pub(super) fn mark(&mut self, key: &str, failed: bool) {
        for pending in &mut self.pending {
            if pending.key == key {
                pending.failed = failed;
            }
        }
        self.save();
    }

    pub(super) fn remove(&mut self, key: &str) {
        self.pending.retain(|pending| pending.key != key);
        self.save();
    }

    pub(super) fn close(&mut self) {
        self.closed = true;
    }

    fn save(&self) {
        orbist_trace::skip!(
            "outbox mutations are recorded by callers via desktop.outbox_resend and desktop.outbox_discard, and save logs write failures to stderr"
        );
        if self.closed {
            return;
        }
        let next = self.path.with_extension("next");
        let written = serde_json::to_vec(&self.pending)
            .map_err(io::Error::from)
            .and_then(|saved| {
                let mut options = fs::OpenOptions::new();
                options.create(true).truncate(true).write(true);
                #[cfg(unix)]
                options.mode(0o600);
                options.open(&next)?.write_all(&saved)
            })
            .and_then(|()| fs::rename(&next, &self.path));
        if let Err(error) = written {
            eprintln!("Cannot keep the writes left to send: {error}");
        }
    }
}
