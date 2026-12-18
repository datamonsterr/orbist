mod merge;
mod restore;
mod retirement;
use crate::execution::Scrubber;
pub use merge::*;
use orbist_cloud::{
    Capability, Category, Custody, Destination, HighWater, Id, PrivateKey, Provider, ProviderKind,
    Reason, Recipient, Resource, Store,
};
pub use restore::*;
pub use retirement::*;
use secrecy::{ExposeSecret, SecretString};
use serde_json::Value;
use std::collections::BTreeSet;

pub const DEFAULT_CATEGORIES: [Category; 11] = [
    Category::Preferences,
    Category::Tools,
    Category::Instructions,
    Category::Skills,
    Category::Mcp,
    Category::AccountReferences,
    Category::Projects,
    Category::Policies,
    Category::History,
    Category::Checkpoints,
    Category::Usage,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SecretConsent {
    pub workspace: Id,
    pub destination: Destination,
    pub recipient: Recipient,
    pub reference: Id,
}
pub struct Wrapped {
    consent: SecretConsent,
    bytes: Vec<u8>,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum NetworkMode {
    #[default]
    Online,
    Privacy,
    Offline,
}

impl NetworkMode {
    pub fn send<T>(
        self,
        endpoint: ProviderKind,
        send: impl FnOnce() -> Result<T, Reason>,
    ) -> Result<T, Reason> {
        match (self, endpoint) {
            (Self::Offline, _) => Err(Reason::Offline),
            (Self::Privacy, ProviderKind::OrbistManaged) => Err(Reason::Denied),
            _ => send(),
        }
    }
}

#[derive(Default, Debug)]
pub struct SyncPolicy {
    pub network: NetworkMode,
    pub excluded: BTreeSet<Category>,
    pub edits: Option<(Id, Destination)>,
    pub secret: Option<SecretConsent>,
}

impl SyncPolicy {
    pub fn wrap_secret(
        &self,
        consent: SecretConsent,
        value: &SecretString,
    ) -> Result<Wrapped, Reason> {
        if Some(consent) != self.secret {
            return Err(Reason::Denied);
        }
        Ok(Wrapped {
            consent,
            bytes: consent.recipient.wrap(value.expose_secret().as_bytes())?,
        })
    }
    pub fn send_secret<'a>(
        &self,
        staged: &'a Wrapped,
        destination: Destination,
    ) -> Result<&'a [u8], Reason> {
        if Some(staged.consent) != self.secret || staged.consent.destination != destination {
            return Err(Reason::Denied);
        }
        Ok(&staged.bytes)
    }
}

fn project(category: Category, source: &Value, scrub: &Scrubber) -> Result<Value, Reason> {
    if category == Category::RawEdits {
        return Ok(scrub.value(source).value().clone());
    }
    let fields = source.as_object().ok_or(Reason::Invalid)?;
    let allowed: &[&str] = match category {
        Category::Checkpoints => &[
            "objective",
            "criteria",
            "progress",
            "results",
            "session_id",
            "artifact_id",
        ],
        Category::AccountReferences => &["name", "account_id", "issuer"],
        Category::History => &["name", "summary", "task_id", "time"],
        Category::Usage => &["name", "tokens", "cost", "time"],
        Category::Preferences => &["name", "theme", "language", "enabled"],
        Category::Instructions | Category::Skills => &["name", "text", "version"],
        Category::Tools | Category::Mcp => &["name", "version", "enabled", "vault_ref"],
        Category::Projects => &["name", "project_id", "branch"],
        Category::Policies => &["name", "scope", "enabled"],
        Category::RawEdits => &[],
    };
    let mut out = serde_json::Map::new();
    for &field in allowed {
        if let Some(value) = fields.get(field)
            && !value.is_object()
            && !value.is_array()
        {
            if field.ends_with("_id") && !value.is_u64() {
                continue;
            }
            out.insert(field.to_string(), scrub.value(value).value().clone());
        }
    }
    Ok(Value::Object(out))
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Pending {
    operation: Id,
    categories: BTreeSet<Category>,
    sealed: Vec<u8>,
}
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Sync {
    workspace: Id,
    destination: Destination,
    authority: u64,
    #[serde(skip)]
    pub policy: SyncPolicy,
    confirmed_categories: BTreeSet<Category>,
    pub stalled: Option<Reason>,
    pending: Option<Pending>,
    receipt: Option<Id>,
    last: Option<(u64, u64)>,
    #[serde(default)]
    base: u64,
    #[serde(default)]
    attempts: u32,
    #[serde(default)]
    retry_at: Option<u64>,
    #[serde(default)]
    conflicts: Vec<StoredConflict>,
    #[serde(skip)]
    marks: Option<HighWater>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct StoredConflict {
    category: Category,
    field: String,
    ours: Option<Value>,
    theirs: Option<Value>,
}

const BACKOFF_BASE: u64 = 5;
const BACKOFF_CAP: u64 = 900;

fn transient(reason: Reason) -> bool {
    matches!(
        reason,
        Reason::Offline | Reason::Unavailable | Reason::Full(_) | Reason::FairUse
    )
}

impl Sync {
    #[must_use]
    pub fn new(destination: Destination, workspace: Id) -> Self {
        Self {
            destination,
            workspace,
            authority: 1,
            policy: SyncPolicy::default(),
            confirmed_categories: BTreeSet::new(),
            stalled: None,
            pending: None,
            receipt: None,
            last: None,
            base: 0,
            attempts: 0,
            retry_at: None,
            conflicts: Vec::new(),
            marks: None,
        }
    }
    pub fn moved(&mut self, destination: Destination, epoch: u64) -> Result<(), Reason> {
        orbist_trace::event!("sync.destination.changed");
        if self.pending.is_some() || epoch < self.authority {
            return Err(Reason::Stale);
        }
        self.destination = destination;
        self.authority = epoch;
        self.policy.edits = None;
        self.policy.secret = None;
        Ok(())
    }
    pub fn guard(&mut self, marks: HighWater) {
        self.marks = Some(marks);
    }
    fn base_revision(&self) -> u64 {
        self.last.map_or(0, |x| x.0).max(self.base)
    }
    #[must_use]
    pub fn due(&self, now: u64) -> bool {
        self.pending.is_some()
            && self.stalled.is_none_or(transient)
            && self.retry_at.is_none_or(|at| now >= at)
    }
    #[must_use]
    pub fn conflicts(&self) -> Vec<Conflict> {
        self.conflicts
            .iter()
            .map(|c| Conflict {
                category: c.category,
                field: c.field.clone(),
                ours: c.ours.clone(),
                theirs: c.theirs.clone(),
            })
            .collect()
    }
    #[must_use]
    pub fn last(&self) -> Option<(u64, u64)> {
        self.last
    }
    #[must_use]
    pub fn pending_bytes(&self) -> Option<&[u8]> {
        self.pending.as_ref().map(|p| p.sealed.as_slice())
    }
    fn allowed(&self, category: Category) -> bool {
        !self.policy.excluded.contains(&category)
            && (category != Category::RawEdits
                || self.policy.edits == Some((self.workspace, self.destination)))
    }
    pub fn stage(
        &mut self,
        keys: &Custody,
        operation: Id,
        source: &[(Category, Value)],
        scrub: &Scrubber,
    ) -> Result<(), Reason> {
        if keys.pin().workspace != self.workspace {
            return Err(Reason::Denied);
        }
        if self.pending.is_some() {
            return Err(Reason::Conflict);
        }
        let mut projected = Vec::new();
        for (category, value) in source {
            if self.allowed(*category) {
                projected.push((*category, project(*category, value, scrub)?));
            }
        }
        if projected.is_empty() {
            return Err(Reason::Denied);
        }
        let base = self.base_revision();
        let sealed = keys.seal(
            base + 1,
            base,
            &serde_json::to_vec(&projected).map_err(|_| Reason::Invalid)?,
        )?;
        self.pending = Some(Pending {
            operation,
            categories: projected.into_iter().map(|x| x.0).collect(),
            sealed,
        });
        Ok(())
    }
    fn publish(
        &self,
        keys: &Custody,
        provider: &dyn Provider,
        store: &Store,
        revision: u64,
    ) -> Result<(), Reason> {
        let p = self.pending.as_ref().ok_or(Reason::Invalid)?;
        if provider.destination() != self.destination
            || keys.pin().workspace != self.workspace
            || p.categories.iter().any(|c| !self.allowed(*c))
        {
            return Err(Reason::Denied);
        }
        keys.verify_pending(revision, &p.sealed)?;
        if p.categories.contains(&Category::RawEdits) {
            provider.offer(Capability::Backup).status?;
        }
        let offer = provider.offer(Capability::Sync);
        offer.status?;
        if offer.limits.iter().any(|l| {
            l.resource == Resource::Storage
                && l.limit.saturating_sub(l.used) < p.sealed.len() as u64
        }) {
            return Err(Reason::Full(Resource::Storage));
        }
        store.publish(
            self.destination,
            self.workspace,
            self.authority,
            self.receipt,
            p.operation,
            &p.sealed,
        )
    }
    pub fn send_peer(
        &self,
        keys: &Custody,
        expected: Recipient,
        observed: Recipient,
        direct: bool,
        relay: Option<&dyn Provider>,
        send: impl FnOnce(Option<Destination>, &[u8]) -> Result<(), Reason>,
    ) -> Result<(), Reason> {
        let pending = self.pending.as_ref().ok_or(Reason::Invalid)?;
        if expected != observed
            || keys.pin().workspace != self.workspace
            || pending.categories.iter().any(|c| !self.allowed(*c))
        {
            return Err(Reason::Denied);
        }
        let revision = self.base_revision() + 1;
        keys.lease(expected, revision)?;
        keys.verify_pending(revision, &pending.sealed)?;
        if direct {
            return self
                .policy
                .network
                .send(ProviderKind::Local, || send(None, &pending.sealed));
        }
        let relay = relay.ok_or(Reason::Offline)?;
        let destination = relay.destination();
        self.policy.network.send(destination.kind, || {
            relay.offer(Capability::Relay).status?;
            send(Some(destination), &pending.sealed)
        })
    }

    pub fn retry(
        &mut self,
        keys: &Custody,
        provider: &dyn Provider,
        store: &Store,
        now: u64,
    ) -> Result<(), Reason> {
        let revision = self.base_revision() + 1;
        let result = self.record(keys).and_then(|()| {
            let publish = || self.publish(keys, provider, store, revision);
            if self.destination.kind == ProviderKind::Local {
                publish()
            } else {
                self.policy.network.send(self.destination.kind, publish)
            }
        });
        self.stalled = result.err();
        match result {
            Err(reason) if transient(reason) => {
                let wait = BACKOFF_BASE
                    .saturating_mul(1 << self.attempts.min(16))
                    .min(BACKOFF_CAP);
                self.attempts = self.attempts.saturating_add(1);
                self.retry_at = Some(now.saturating_add(wait));
            }
            _ => {
                self.attempts = 0;
                self.retry_at = None;
            }
        }
        result?;
        self.last = Some((revision, now));
        self.base = revision;
        let pending = self.pending.take().ok_or(Reason::Invalid)?;
        self.receipt = Some(pending.operation);
        self.confirmed_categories = pending.categories;
        Ok(())
    }
}

impl Sync {
    fn record(&mut self, keys: &Custody) -> Result<(), Reason> {
        match (self.marks.as_mut(), self.pending.as_ref()) {
            (Some(marks), Some(pending)) => marks.record(keys.pin(), &pending.sealed),
            _ => Ok(()),
        }
    }

    pub fn observe(&mut self, keys: &Custody, remote: (Id, &[u8]), now: u64) -> Result<(), Reason> {
        let revision = keys.pin().revision(remote.1)?;
        if self.pending.is_some() {
            return Err(Reason::Conflict);
        }
        if keys.pin().workspace != self.workspace || revision <= self.base_revision() {
            return Err(Reason::Stale);
        }
        self.base = revision;
        self.receipt = Some(remote.0);
        self.last = Some((revision, now));
        Ok(())
    }

    pub fn rebase(
        &mut self,
        keys: &Custody,
        proof: &PrivateKey,
        base: Option<&[u8]>,
        theirs: (Id, &[u8]),
    ) -> Result<Vec<Conflict>, Reason> {
        self.rebase_with(keys, proof, base, theirs, None)
    }

    pub fn resolve(
        &mut self,
        keys: &Custody,
        proof: &PrivateKey,
        base: Option<&[u8]>,
        theirs: (Id, &[u8]),
        picks: &[Choice],
    ) -> Result<(), Reason> {
        match self.rebase_with(keys, proof, base, theirs, Some(picks))? {
            held if held.is_empty() => Ok(()),
            _ => Err(Reason::Conflict),
        }
    }

    #[must_use]
    pub fn base(&self) -> u64 {
        self.base_revision()
    }

    #[must_use]
    pub fn base_copy(&self) -> Option<Id> {
        self.receipt
    }

    fn rebase_with(
        &mut self,
        keys: &Custody,
        proof: &PrivateKey,
        base: Option<&[u8]>,
        theirs: (Id, &[u8]),
        picks: Option<&[Choice]>,
    ) -> Result<Vec<Conflict>, Reason> {
        let pin = keys.pin();
        let pending = self.pending.as_ref().ok_or(Reason::Invalid)?;
        let remote = pin.revision(theirs.1)?;
        if pin.workspace != self.workspace || remote <= self.base_revision() {
            return Err(Reason::Stale);
        }
        let decode = |bytes: &[u8]| -> Result<Snapshot, Reason> {
            let revision = pin.revision(bytes)?;
            serde_json::from_slice(&pin.open(proof, revision, bytes)?).map_err(|_| Reason::Corrupt)
        };
        let common = base.map(decode).transpose()?.unwrap_or_default();
        let mut merged = merge(&common, &decode(&pending.sealed)?, &decode(theirs.1)?);
        if let Some(picks) = picks {
            settle(&mut merged.snapshot, &merged.conflicts, picks)?;
            merged.conflicts.clear();
        }
        if !merged.conflicts.is_empty() {
            self.stalled = Some(Reason::Conflict);
            self.conflicts = merged
                .conflicts
                .iter()
                .map(|c| StoredConflict {
                    category: c.category,
                    field: c.field.clone(),
                    ours: c.ours.clone(),
                    theirs: c.theirs.clone(),
                })
                .collect();
            return Ok(merged.conflicts);
        }
        let snapshot: Snapshot = merged
            .snapshot
            .into_iter()
            .filter(|(category, _)| self.allowed(*category))
            .collect();
        if snapshot.is_empty() {
            return Err(Reason::Denied);
        }
        let sealed = keys.seal(
            remote + 1,
            remote,
            &serde_json::to_vec(&snapshot).map_err(|_| Reason::Invalid)?,
        )?;
        self.pending = Some(Pending {
            operation: pending.operation,
            categories: snapshot.into_iter().map(|x| x.0).collect(),
            sealed,
        });
        self.base = remote;
        self.receipt = Some(theirs.0);
        self.stalled = None;
        self.conflicts.clear();
        self.attempts = 0;
        self.retry_at = None;
        Ok(Vec::new())
    }
}

pub struct SyncState {
    pub destination: Destination,
    pub categories: Vec<Category>,
    pub last: Option<(u64, u64)>,
    pub stalled: Option<Reason>,
    pub pending: u64,
    pub retry_at: Option<u64>,
}

impl Sync {
    #[must_use]
    pub fn status(&self) -> SyncState {
        SyncState {
            destination: self.destination,
            categories: self
                .pending
                .as_ref()
                .map_or(&self.confirmed_categories, |p| &p.categories)
                .iter()
                .copied()
                .collect(),
            last: self.last,
            stalled: self.stalled,
            pending: u64::from(self.pending.is_some()),
            retry_at: self.retry_at,
        }
    }

    pub fn save(&self, keys: &Custody, path: &std::path::Path) -> Result<(), Reason> {
        if self.workspace != keys.pin().workspace {
            return Err(Reason::Denied);
        }
        let record = keys.protect_local(&serde_json::to_vec(self).map_err(|_| Reason::Invalid)?)?;
        restore::staged_file(path, &record)?
            .persist(path)
            .map_err(|_| Reason::Unavailable)?;
        Ok(())
    }

    pub fn resume(
        keys: &Custody,
        path: &std::path::Path,
        destination: Destination,
        policy: SyncPolicy,
    ) -> Result<Self, Reason> {
        orbist_trace::skip!("Explicit sync destination must match saved state");
        let sync = Self::resume_saved(keys, path, policy)?;
        if sync.destination != destination {
            return Err(Reason::Denied);
        }
        Ok(sync)
    }
    pub fn resume_saved(
        keys: &Custody,
        path: &std::path::Path,
        policy: SyncPolicy,
    ) -> Result<Self, Reason> {
        orbist_trace::skip!("Read the authenticated destination after a move");
        let bytes = std::fs::read(path).map_err(|_| Reason::Unavailable)?;
        let (plain, migrated) = keys.open_local(&bytes)?;
        let mut sync: Self = serde_json::from_slice(&plain).map_err(|_| Reason::Corrupt)?;
        if sync.workspace != keys.pin().workspace {
            return Err(Reason::Denied);
        }
        sync.policy = policy;
        if migrated {
            sync.save(keys, path)?;
        }
        Ok(sync)
    }
}
