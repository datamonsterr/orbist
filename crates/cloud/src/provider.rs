use crate::{
    ApprovedPlan, ApprovedPrune, Context, Copy, Digest, Id, Offer, Reason, Receipt, Resource,
    SealedChunk, SealedManifest, Transition, Usage,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderKind {
    #[default]
    Local,
    OrbistManaged,
    Cloudflare,
    Docker,
}
impl ProviderKind {
    pub const ALL: [Self; 4] = [
        Self::Local,
        Self::OrbistManaged,
        Self::Cloudflare,
        Self::Docker,
    ];
    pub const SELF_HOSTED: [Self; 2] = [Self::Cloudflare, Self::Docker];
    fn required(self) -> &'static [Binding] {
        match self {
            Self::Local => &[],
            Self::OrbistManaged => &[Binding::Session],
            Self::Cloudflare => &[Binding::Worker, Binding::D1],
            Self::Docker => &[Binding::Volume, Binding::Container],
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Destination {
    pub kind: ProviderKind,
    pub instance: Id,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Capability {
    Discovery,
    Sync,
    History,
    Backup,
    Relay,
    Inbox,
    Witness,
    Health,
    Push,
}
impl Capability {
    pub const ALL: [Self; 9] = [
        Self::Discovery,
        Self::Sync,
        Self::History,
        Self::Backup,
        Self::Relay,
        Self::Inbox,
        Self::Witness,
        Self::Health,
        Self::Push,
    ];
}
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Binding {
    Session,
    Worker,
    D1,
    Volume,
    Container,
    R2,
    SqliteObject,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Category {
    Preferences,
    Tools,
    Instructions,
    Skills,
    Mcp,
    AccountReferences,
    Projects,
    Policies,
    History,
    Checkpoints,
    Usage,
    RawEdits,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Routes {
    pub primary: Destination,
    pub overrides: BTreeMap<Capability, Destination>,
}
pub struct Effective {
    pub destination: Destination,
    pub inherited: bool,
    pub scopes: Vec<Binding>,
    pub limits: Vec<Usage>,
    pub status: Result<(), Reason>,
}
impl Routes {
    #[must_use]
    pub fn resolve(&self, capability: Capability, providers: &[&dyn Provider]) -> Effective {
        let route = self.overrides.get(&capability);
        let destination = route.copied().unwrap_or(self.primary);
        let mut offer = providers
            .iter()
            .find(|p| p.destination() == destination)
            .map_or_else(
                || Effective {
                    destination,
                    inherited: false,
                    scopes: vec![],
                    limits: vec![],
                    status: Err(Reason::Unavailable),
                },
                |p| p.offer(capability),
            );
        offer.inherited = route.is_none();
        offer
    }
    pub fn set_relay(&mut self, destination: Destination) {
        orbist_trace::event!("cloud.relay_route_set");
        self.overrides.insert(Capability::Relay, destination);
    }
    pub fn clear_relay(&mut self) {
        orbist_trace::event!("cloud.relay_route_cleared");
        self.overrides.remove(&Capability::Relay);
    }
    #[must_use]
    pub fn relay_destination(&self) -> Destination {
        orbist_trace::skip!(
            "Reads the configured relay destination, defaulting when no override exists"
        );
        self.overrides
            .get(&Capability::Relay)
            .copied()
            .unwrap_or(self.primary)
    }
    pub fn relay_availability(
        &self,
        enabled: bool,
        providers: &[&dyn Provider],
    ) -> Result<Destination, Reason> {
        orbist_trace::skip!(
            "Derives availability from the route table and consumer policy without changing state"
        );
        if !enabled {
            return Err(Reason::Denied);
        }
        let effective = self.resolve(Capability::Relay, providers);
        effective.status?;
        Ok(effective.destination)
    }
}

pub struct Plan {
    pub relay_remaining: Option<u64>,
    pub granted: BTreeSet<Binding>,
    pub selected: BTreeSet<Binding>,
    pub unavailable: BTreeMap<Binding, Reason>,
    pub allowed: BTreeSet<Capability>,
}
impl Plan {
    #[must_use]
    pub fn free() -> Self {
        Self {
            relay_remaining: None,
            granted: ProviderKind::ALL
                .into_iter()
                .flat_map(ProviderKind::required)
                .copied()
                .chain([Binding::R2, Binding::SqliteObject])
                .collect(),
            selected: BTreeSet::new(),
            unavailable: BTreeMap::new(),
            allowed: Capability::ALL.into(),
        }
    }
}
pub struct Summary {
    pub destination: Destination,
    pub categories: Vec<Category>,
    pub missing: Vec<Binding>,
    pub remote_recovery: bool,
}
pub trait Platform {
    fn ensure(&mut self, destination: Destination, binding: Binding) -> Result<Id, Reason>;
}
pub trait Provider: Send + Sync {
    fn destination(&self) -> Destination;
    fn provision(&mut self, plan: &Plan, platform: &mut dyn Platform) -> Result<(), Reason>;
    fn health(&self) -> Result<(), Reason>;
    fn summary(&self) -> Summary;
    fn offer(&self, capability: Capability) -> Effective;
    fn kind(&self) -> ProviderKind {
        self.destination().kind
    }
    fn inspect(&self, _: &Context) -> Result<Vec<Offer>, Reason> {
        Ok(Capability::ALL
            .into_iter()
            .map(|capability| {
                let offered = self.offer(capability);
                Offer {
                    capability,
                    scopes: offered.scopes,
                    limits: offered.limits,
                    status: offered.status,
                }
            })
            .collect())
    }
    fn head(&self, _: &Context) -> Result<Option<Copy>, Reason> {
        Err(Reason::Unavailable)
    }
    fn put(&self, _: &Context, _: &SealedChunk) -> Result<Digest, Reason> {
        Err(Reason::Unavailable)
    }
    fn get(&self, _: &Context, _: Digest) -> Result<SealedChunk, Reason> {
        Err(Reason::Unavailable)
    }
    fn publish(&self, _: &Context, _: &SealedManifest) -> Result<Copy, Reason> {
        Err(Reason::Unavailable)
    }
    fn transition(&self, _: &Context, _: &Transition) -> Result<Receipt, Reason> {
        Err(Reason::Unavailable)
    }
    fn receipt(&self, _: &Context) -> Result<Option<Receipt>, Reason> {
        Err(Reason::Unavailable)
    }
    fn prune(&self, _: &Context, _: &ApprovedPrune) -> Result<Usage, Reason> {
        Err(Reason::Unavailable)
    }
}
pub struct Service {
    destination: Destination,
    ids: BTreeMap<Binding, Id>,
    allowed: BTreeSet<Capability>,
    blocked: Option<Reason>,
    relay_remaining: Option<u64>,
    pub limits: Vec<Usage>,
    pub pinned: bool,
}
impl Default for Service {
    fn default() -> Self {
        Self::new(Destination::default())
    }
}
impl Service {
    #[must_use]
    pub fn new(destination: Destination) -> Self {
        let limits = if destination.kind == ProviderKind::OrbistManaged {
            Resource::ALL.map(Usage::empty).to_vec()
        } else {
            vec![]
        };
        Self {
            destination,
            ids: BTreeMap::new(),
            allowed: Capability::ALL.into(),
            blocked: None,
            relay_remaining: None,
            limits,
            pinned: false,
        }
    }
    pub fn upgrade(
        &self,
        host: &mut dyn UpgradeHost,
        compatibility: Compatibility,
    ) -> Result<(), Reason> {
        if !ProviderKind::SELF_HOSTED.contains(&self.destination.kind) {
            return Err(Reason::Unsupported);
        }
        if self.pinned {
            return Ok(());
        }
        if compatibility == (Compatibility::Breaking { confirmed: false }) {
            return Err(Reason::Denied);
        }
        host.step(Stage::Quiesce)?;
        let backup = host.snapshot();
        for stage in &Stage::ALL[1..] {
            if let Err(error) = host.step(*stage) {
                host.restore(backup);
                return Err(error);
            }
        }
        Ok(())
    }
}
impl Provider for Service {
    fn destination(&self) -> Destination {
        self.destination
    }
    fn health(&self) -> Result<(), Reason> {
        if let Some(reason) = self.blocked {
            return Err(reason);
        }
        if self
            .destination
            .kind
            .required()
            .iter()
            .any(|b| !self.ids.contains_key(b))
        {
            return Err(Reason::Unavailable);
        }
        Ok(())
    }
    fn provision(&mut self, plan: &Plan, platform: &mut dyn Platform) -> Result<(), Reason> {
        let kind = self.destination.kind;
        self.allowed.clone_from(&plan.allowed);
        self.relay_remaining = plan.relay_remaining;
        let required = kind.required();
        if plan.selected.iter().any(|b| {
            kind != ProviderKind::Cloudflare || !matches!(b, Binding::R2 | Binding::SqliteObject)
        }) {
            return Err(Reason::Unsupported);
        }
        self.blocked = None;
        for b in required.iter().chain(&plan.selected) {
            let refusal = if plan.granted.contains(b) {
                plan.unavailable.get(b).copied()
            } else {
                Some(Reason::MissingScope(*b))
            };
            if let Some(reason) = refusal {
                if required.contains(b) {
                    self.blocked = Some(reason);
                }
                return Err(reason);
            }
        }
        for &b in required.iter().chain(&plan.selected) {
            if let std::collections::btree_map::Entry::Vacant(entry) = self.ids.entry(b) {
                entry.insert(platform.ensure(self.destination, b)?);
            }
        }
        Ok(())
    }
    fn summary(&self) -> Summary {
        use Category::{
            AccountReferences, Checkpoints, History, Instructions, Mcp, Policies, Preferences,
            Projects, Skills, Tools, Usage,
        };
        Summary {
            destination: self.destination,
            categories: vec![
                Preferences,
                Tools,
                Instructions,
                Skills,
                Mcp,
                AccountReferences,
                Projects,
                Policies,
                History,
                Checkpoints,
                Usage,
            ],
            missing: self
                .destination
                .kind
                .required()
                .iter()
                .copied()
                .filter(|b| {
                    !self.ids.contains_key(b) || self.blocked == Some(Reason::MissingScope(*b))
                })
                .collect(),
            remote_recovery: self.destination.kind != ProviderKind::Local
                && self.offer(Capability::Backup).status.is_ok(),
        }
    }
    fn offer(&self, capability: Capability) -> Effective {
        let status = self.health().and_then(|()| {
            if self.destination.kind == ProviderKind::OrbistManaged
                && capability == Capability::Relay
                && self.relay_remaining == Some(0)
            {
                Err(Reason::FairUse)
            } else if !self.allowed.contains(&capability) {
                Err(Reason::Denied)
            } else if self.destination.kind == ProviderKind::Local
                && matches!(
                    capability,
                    Capability::Witness | Capability::Push | Capability::Relay
                )
            {
                Err(Reason::Unsupported)
            } else {
                Ok(())
            }
        });
        Effective {
            destination: self.destination,
            inherited: false,
            scopes: self.destination.kind.required().to_vec(),
            limits: self.limits.clone(),
            status,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Quiesce,
    VerifyBackup,
    Install,
    Probe,
    Reopen,
}
impl Stage {
    pub const ALL: [Self; 5] = [
        Self::Quiesce,
        Self::VerifyBackup,
        Self::Install,
        Self::Probe,
        Self::Reopen,
    ];
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Compatibility {
    Compatible,
    Breaking { confirmed: bool },
}
pub trait UpgradeHost {
    fn step(&mut self, stage: Stage) -> Result<(), Reason>;
    fn snapshot(&self) -> (u64, Vec<u8>);
    fn restore(&mut self, snapshot: (u64, Vec<u8>));
}

impl ApprovedPlan {
    #[must_use]
    pub fn plan(&self) -> Plan {
        Plan {
            selected: self.selected.iter().copied().collect(),
            ..Plan::free()
        }
    }
}
