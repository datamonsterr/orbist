use super::{Binding, Chain, Context, Https};
use crate::{
    desktop::Journal,
    execution::{Authority, DeviceVault, Scrubber, Source, Vault, policy_revision},
};
use orbist_fleet::Coordinator;
use orbist_policy::Operation;
use orbist_protocol::{PeerIdentity, Refusal, Timestamp};
use orbist_system1::{Failure, Scope, Snapshot};
use serde::Deserialize;
use std::{io::Read, path::Path, time::Instant};

pub const BINDINGS: &str = "system1-providers.json";
pub const CA: &str = "system1-providers-ca.pem";
const LIMIT: u64 = 65_536;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u16,
    bindings: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    target: orbist_system1::Target,
    destination: String,
    model: String,
    key: String,
    revision: u64,
    slot: String,
    estimated_micros: Option<u64>,
    price_per_million: Option<u64>,
}

#[must_use]
pub fn bindings(data: &Path) -> Vec<Binding> {
    let path = data.join(BINDINGS);
    let Ok(meta) = path.symlink_metadata() else {
        return Vec::new();
    };
    if !meta.is_file() {
        return Vec::new();
    }
    let mut raw = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| f.take(LIMIT + 1).read_to_end(&mut raw));
    if read.is_err() || raw.len() as u64 > LIMIT {
        return Vec::new();
    }
    let Ok(document) = serde_json::from_slice::<Document>(&raw) else {
        return Vec::new();
    };
    if document.version != 1 || document.bindings.len() > 16 {
        return Vec::new();
    }
    document
        .bindings
        .into_iter()
        .map(|e| Binding {
            target: e.target,
            destination: e.destination,
            model: e.model,
            key: e.key,
            revision: e.revision,
            slot: orbist_system1::Slot {
                id: e.slot,
                estimated_micros: e.estimated_micros,
            },
            price_per_million: e.price_per_million,
        })
        .collect()
}

#[must_use]
pub fn transport(data: &Path) -> Https {
    std::fs::read(data.join(CA))
        .ok()
        .and_then(|pem| Https::trusting(&pem))
        .unwrap_or_default()
}

pub struct Local {
    identity: PeerIdentity,
    now: Timestamp,
    verdict: Result<(), Refusal>,
}

impl Authority for Local {
    fn identity(&self) -> &PeerIdentity {
        &self.identity
    }

    fn confirms(&self, peer: &PeerIdentity) -> Result<(), Refusal> {
        if *peer == self.identity {
            self.verdict
        } else {
            Err(Refusal::ForeignTailnet)
        }
    }

    fn now(&self) -> Timestamp {
        self.now
    }
}

pub struct Session<'a> {
    pub data: &'a Path,
    pub snapshot: &'a Snapshot,
    pub source: Source,
    pub session: &'a str,
    pub operation: &'a str,
    pub deadline_ms: u32,
}

pub fn with_chain<R>(
    home: &mut Coordinator,
    session: &Session<'_>,
    work: impl FnOnce(&mut Chain<'_, Journal<'_>, Local>) -> R,
) -> Option<R> {
    orbist_trace::skip!(
        "Builds the judgment chain from provider bindings and vault keys; those are sensitive"
    );
    if !session.snapshot.effective.enabled {
        return None;
    }
    let bindings = bindings(session.data);
    if bindings.is_empty() {
        return None;
    }
    let config = &session.snapshot.effective;
    let identity = home.identity().clone();
    let authority = Local {
        verdict: home.confirms(&identity),
        now: home.now(),
        identity: identity.clone(),
    };
    let vault = DeviceVault::new(session.data);
    let scrubber = Scrubber::new(
        bindings
            .iter()
            .filter_map(|b| vault.load(&b.key).ok().flatten()),
    )
    .ok()?;
    let project = match &session.snapshot.scope {
        Scope::Project { project, .. } => project.clone(),
        Scope::Computer { .. } => "global".into(),
    };
    let context = Context {
        peer: identity,
        source: session.source,
        project,
        session: session.session.to_owned(),
        operation: session.operation.to_owned(),
        policy_revision: policy_revision(&Journal(home), super::ACTION).ok()?,
        computer_revision: session.snapshot.computer_revision,
        project_revision: session.snapshot.applied_revision,
    };
    let mut transport = transport(session.data);
    let started = Instant::now();
    let deadline = config.limits.deadline_ms.min(session.deadline_ms);
    let remaining = || {
        deadline.saturating_sub(u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX))
    };
    let data = session.data;
    let authorize = |binding: &Binding, _: &Operation| {
        if bindings_current(data, binding) {
            Ok(())
        } else {
            Err(Failure::Revoked)
        }
    };
    let mut journal = Journal(home);
    let mut record = |_: super::Paid| {};
    let mut chain = Chain {
        journal: &mut journal,
        home: &authority,
        context: &context,
        config,
        bindings: &bindings,
        authorize: &authorize,
        vault: &vault,
        scrubber: &scrubber,
        transport: &mut transport,
        remaining_ms: &remaining,
        record: &mut record,
    };
    Some(work(&mut chain))
}

fn bindings_current(data: &Path, binding: &Binding) -> bool {
    bindings(data).iter().any(|b| b == binding)
}
