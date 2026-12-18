use crate::{
    ApprovedPrune, Capability, Context, Copy, Destination, Digest, Effective, Id, Ledger, Offer,
    Plan, Platform, Provider, ProviderKind, Reason, Receipt, Resource, SealedChunk, SealedManifest,
    Secrets, Service, Summary, Transition, Transport, Usage,
    remote::{Auth, Remote},
};
use std::sync::Arc;

pub struct OrbistManaged {
    service: Service,
    link: Option<Remote>,
}

impl OrbistManaged {
    #[must_use]
    pub fn new(instance: Id) -> Self {
        Self {
            service: Service::new(Self::destination_of(instance)),
            link: None,
        }
    }
    fn destination_of(instance: Id) -> Destination {
        Destination {
            kind: ProviderKind::OrbistManaged,
            instance,
        }
    }
    #[must_use]
    pub fn connect(
        instance: Id,
        endpoint: Box<dyn Transport>,
        secrets: Arc<dyn Secrets>,
        session: &str,
    ) -> Self {
        let destination = Self::destination_of(instance);
        Self {
            service: Service::new(destination),
            link: Some(Remote {
                transport: endpoint,
                auth: Auth {
                    secrets,
                    name: session.to_owned(),
                    header: "authorization",
                    scheme: "Bearer",
                },
                destination,
            }),
        }
    }
    pub fn refresh(&mut self, account: &Ledger) -> Result<(), Reason> {
        self.service.limits = Resource::ALL
            .into_iter()
            .map(|r| account.usage(r))
            .collect::<Result<_, _>>()?;
        Ok(())
    }
    pub fn sync_limits(&mut self, ctx: &Context) -> Result<(), Reason> {
        let offers = self.inspect(ctx)?;
        let limits = offers
            .into_iter()
            .find(|o| !o.limits.is_empty())
            .ok_or(Reason::Corrupt)?
            .limits;
        self.service.limits = limits;
        Ok(())
    }
    pub fn into_store(self, workspace: Id) -> Result<crate::Store, Reason> {
        orbist_trace::skip!("Transfer authenticated connection without logging its credentials");
        crate::Store::hosted(self.link.ok_or(Reason::Unavailable)?, workspace)
    }
    fn link(&self) -> Result<&Remote, Reason> {
        self.link.as_ref().ok_or(Reason::Unavailable)
    }
    fn reserve(&self, bytes: usize) -> Result<(), Reason> {
        let bytes = u64::try_from(bytes).map_err(|_| Reason::Invalid)?;
        let full = self
            .service
            .limits
            .iter()
            .any(|u| u.resource == Resource::Storage && u.used.saturating_add(bytes) > u.limit);
        if full {
            return Err(Reason::Full(Resource::Storage));
        }
        Ok(())
    }
}

impl Provider for OrbistManaged {
    fn destination(&self) -> Destination {
        self.service.destination()
    }
    fn provision(&mut self, plan: &Plan, platform: &mut dyn Platform) -> Result<(), Reason> {
        self.service.provision(plan, platform)
    }
    fn health(&self) -> Result<(), Reason> {
        self.service.health()
    }
    fn summary(&self) -> Summary {
        self.service.summary()
    }
    fn offer(&self, capability: Capability) -> Effective {
        self.service.offer(capability)
    }
    fn inspect(&self, ctx: &Context) -> Result<Vec<Offer>, Reason> {
        self.link()?.inspect(ctx)
    }
    fn head(&self, ctx: &Context) -> Result<Option<Copy>, Reason> {
        self.link()?.head(ctx)
    }
    fn put(&self, ctx: &Context, chunk: &SealedChunk) -> Result<Digest, Reason> {
        self.reserve(chunk.bytes().len())?;
        self.link()?.put(ctx, chunk)
    }
    fn get(&self, ctx: &Context, digest: Digest) -> Result<SealedChunk, Reason> {
        self.link()?.get(ctx, digest)
    }
    fn publish(&self, ctx: &Context, manifest: &SealedManifest) -> Result<Copy, Reason> {
        self.reserve(manifest.sealed.len())?;
        self.link()?.publish(ctx, manifest)
    }
    fn transition(&self, ctx: &Context, step: &Transition) -> Result<Receipt, Reason> {
        self.link()?.transition(ctx, step)
    }
    fn receipt(&self, ctx: &Context) -> Result<Option<Receipt>, Reason> {
        self.link()?.receipt(ctx)
    }
    fn prune(&self, ctx: &Context, plan: &ApprovedPrune) -> Result<Usage, Reason> {
        self.link()?.prune(ctx, plan)
    }
}

impl crate::Witness for OrbistManaged {
    fn vote(&self, request: &crate::SignedBallot) -> Result<crate::SignedVote, Reason> {
        orbist_trace::skip!("Routes cloud witness ballot vote over OrbistManaged transport");
        let decoded = request.decode(None)?;
        self.link()?.witness_vote(&decoded.workspace, request)
    }
}
