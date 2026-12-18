use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use orbist_fleet::Coordinator;
use orbist_protocol::PeerIdentity;
use serde_json::{Map, Value};

use super::routing::identified;
use super::scrub::{Scrubbed, Scrubber};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Log,
    Diagnostic,
    Timeline,
    Fixture,
    Card,
}

impl Surface {
    pub const ALL: [Self; 5] = [
        Self::Log,
        Self::Diagnostic,
        Self::Timeline,
        Self::Fixture,
        Self::Card,
    ];
}

pub trait Surfaces {
    fn write(&mut self, surface: Surface, body: &Scrubbed);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Channel {
    Audit,
    Usage,
    Feedback,
    Push,
    Provider,
}

impl Channel {
    pub const ALL: [Self; 5] = [
        Self::Audit,
        Self::Usage,
        Self::Feedback,
        Self::Push,
        Self::Provider,
    ];

    #[must_use]
    pub const fn baseline(self) -> &'static [&'static str] {
        match self {
            Self::Audit => &["action", "outcome", "task", "time"],
            Self::Usage => &["account", "provider", "time", "tokens"],
            Self::Feedback => &["message", "version"],
            Self::Push => &["kind", "task"],
            Self::Provider => &["model", "prompt"],
        }
    }

    #[must_use]
    pub const fn needs_preview(self) -> bool {
        matches!(self, Self::Feedback)
    }
}

pub trait Outbound {
    fn send(&mut self, channel: Channel, destination: &str, body: Scrubbed);

    fn try_send(&mut self, channel: Channel, destination: &str, body: Scrubbed) -> io::Result<()> {
        orbist_trace::skip!("Infallible sinks record the report in send");
        self.send(channel, destination, body);
        Ok(())
    }
}

pub const USAGE_DESTINATION: &str = "This computer · diagnostics.jsonl";

pub struct UsageLog(pub PathBuf);

impl UsageLog {
    pub fn set_reporting(directory: &Path, enabled: bool) -> io::Result<()> {
        orbist_trace::event!("diagnostics.consent", "enabled": enabled);
        let path = directory.join("usage-consent");
        if !enabled {
            return match fs::remove_file(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            };
        }
        let mut consent = tempfile::NamedTempFile::new_in(directory)?;
        consent.write_all(USAGE_DESTINATION.as_bytes())?;
        consent.persist(path)?;
        Ok(())
    }

    #[must_use]
    pub fn settings(directory: &Path) -> Settings {
        orbist_trace::skip!("Reads destination-specific consent before each phone flush");
        let mut settings = Settings::default();
        if fs::read_to_string(directory.join("usage-consent"))
            .as_deref()
            .ok()
            == Some(USAGE_DESTINATION)
        {
            settings.enable(Channel::Usage, USAGE_DESTINATION);
        }
        settings
    }
}

impl Outbound for UsageLog {
    fn send(&mut self, channel: Channel, destination: &str, body: Scrubbed) {
        orbist_trace::skip!("Direct sink calls delegate to the fallible log writer");
        if let Err(error) = self.try_send(channel, destination, body) {
            orbist_trace::err!("Cannot record diagnostic: {error}");
        }
    }

    fn try_send(&mut self, channel: Channel, destination: &str, body: Scrubbed) -> io::Result<()> {
        orbist_trace::skip!(
            "The reporting caller records delivery without logging diagnostic content"
        );
        if channel != Channel::Usage || destination != USAGE_DESTINATION {
            return Err(io::Error::other("unexpected diagnostic destination"));
        }
        let mut options = fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .create(true)
            .append(true)
            .open(self.0.join("diagnostics.jsonl"))?;
        file.write_all(format!("{}\n", body.value()).as_bytes())?;
        file.sync_data()
    }
}

#[derive(Debug, Default)]
pub struct Settings {
    destinations: BTreeMap<Channel, (String, u64)>,
    changes: u64,
}

impl Settings {
    pub fn enable(&mut self, channel: Channel, destination: &str) {
        self.changes += 1;
        self.destinations
            .insert(channel, (destination.to_owned(), self.changes));
    }

    pub fn disable(&mut self, channel: Channel) {
        self.destinations.remove(&channel);
    }
}

#[derive(Debug, Clone)]
pub struct Report {
    channel: Channel,
    consent: (String, u64),
    body: Scrubbed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Withheld {
    #[error("the diagnostic destination is unavailable")]
    Unavailable,
    #[error("sharing was turned off or retargeted")]
    Revoked,
    #[error("the preview was not saved")]
    PreviewFailed,
    #[error("no decision was given for this preview")]
    Unanswered,
    #[error("sharing was declined")]
    Declined,
}

#[must_use]
pub fn prepare(
    scrubber: &Scrubber,
    settings: &Settings,
    channel: Channel,
    fields: &Map<String, Value>,
) -> Option<Report> {
    let consent = settings.destinations.get(&channel)?.clone();
    let allowed: Map<String, Value> = channel
        .baseline()
        .iter()
        .filter_map(|&name| Some((name.to_owned(), fields.get(name)?.clone())))
        .collect();
    Some(Report {
        channel,
        consent,
        body: scrubber.value(&Value::Object(allowed)),
    })
}

pub fn deliver(
    report: Report,
    settings: &Settings,
    outbound: &mut (impl Outbound + ?Sized),
) -> Result<(), Withheld> {
    if report.channel.needs_preview() {
        return Err(Withheld::Unanswered);
    }
    send(report, settings, outbound)
}

fn send(
    report: Report,
    settings: &Settings,
    outbound: &mut (impl Outbound + ?Sized),
) -> Result<(), Withheld> {
    orbist_trace::skip!("Callers trace the delivery decision; this only checks current consent");
    if settings.destinations.get(&report.channel) != Some(&report.consent) {
        return Err(Withheld::Revoked);
    }
    outbound
        .try_send(report.channel, &report.consent.0, report.body)
        .map_err(|_| Withheld::Unavailable)
}

pub trait PreviewStore {
    fn save(&mut self, body: &Scrubbed) -> Option<u64>;
}

#[derive(Debug)]
pub struct Preview {
    id: u64,
    report: Report,
}

pub struct QueuedPreview {
    preview: Preview,
    owner: PeerIdentity,
}

impl QueuedPreview {
    pub fn release(
        self,
        home: &Coordinator,
        sender: &PeerIdentity,
        settings: &Settings,
        outbound: &mut (impl Outbound + ?Sized),
    ) -> Result<(), Withheld> {
        if (sender != home.identity() && sender != &self.owner)
            || identified(home, &self.owner).is_err()
        {
            return Err(Withheld::Revoked);
        }
        send(self.preview.report, settings, outbound)
    }
}

impl Preview {
    pub fn approve(
        self,
        home: &Coordinator,
        owner: PeerIdentity,
        id: u64,
    ) -> Result<QueuedPreview, Withheld> {
        if id != self.id {
            return Err(Withheld::Unanswered);
        }
        identified(home, &owner).map_err(|_| Withheld::Revoked)?;
        Ok(QueuedPreview {
            preview: self,
            owner,
        })
    }

    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    #[must_use]
    pub fn body(&self) -> &Scrubbed {
        &self.report.body
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Approve(u64),
    Decline,
}

pub fn preview(report: Report, store: &mut impl PreviewStore) -> Result<Preview, Withheld> {
    let id = store.save(&report.body).ok_or(Withheld::PreviewFailed)?;
    Ok(Preview { id, report })
}

pub fn submit(
    preview: Preview,
    answer: Option<Answer>,
    settings: &Settings,
    outbound: &mut (impl Outbound + ?Sized),
) -> Result<(), Withheld> {
    match answer {
        Some(Answer::Approve(id)) if id == preview.id => send(preview.report, settings, outbound),
        Some(Answer::Decline) => Err(Withheld::Declined),
        _ => Err(Withheld::Unanswered),
    }
}
