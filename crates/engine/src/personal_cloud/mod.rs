mod restore;
use crate::execution::Scrubber;
use orbist_cloud::{
    Capability, Category, Custody, Destination, Id, Provider, ProviderKind, Reason, Recipient,
    Resource, Store,
};
pub use restore::*;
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
        }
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
        let base = self.last.map_or(0, |x| x.0);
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
        let revision = self.last.map_or(1, |x| x.0 + 1);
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
        let revision = self.last.map_or(1, |x| x.0 + 1);
        let publish = || self.publish(keys, provider, store, revision);
        let result = if self.destination.kind == ProviderKind::Local {
            publish()
        } else {
            self.policy.network.send(self.destination.kind, publish)
        };
        self.stalled = result.err();
        result?;
        self.last = Some((revision, now));
        let pending = self.pending.take().ok_or(Reason::Invalid)?;
        self.receipt = Some(pending.operation);
        self.confirmed_categories = pending.categories;
        Ok(())
    }
}

pub struct SyncState {
    pub destination: Destination,
    pub categories: Vec<Category>,
    pub last: Option<(u64, u64)>,
    pub stalled: Option<Reason>,
    pub pending: u64,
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
        let bytes = std::fs::read(path).map_err(|_| Reason::Unavailable)?;
        let mut sync: Self =
            serde_json::from_slice(&keys.read_local(&bytes)?).map_err(|_| Reason::Corrupt)?;
        if sync.workspace != keys.pin().workspace || sync.destination != destination {
            return Err(Reason::Denied);
        }
        sync.policy = policy;
        Ok(sync)
    }
}
