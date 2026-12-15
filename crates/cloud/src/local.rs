use crate::{
    ApprovedPrune, Capability, Context, Copy, Destination, Digest, Effective, Id, Plan, Platform,
    Provider, ProviderKind, Reason, Receipt, Resource, SealedChunk, SealedManifest, Service, Store,
    Summary, Transition, Usage, digest, remote::usage,
};
use std::{
    path::Path,
    sync::{Mutex, MutexGuard},
};

pub struct Local {
    service: Service,
    store: Option<Mutex<Store>>,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Local {
    #[must_use]
    pub fn new(instance: Id) -> Self {
        Self {
            service: Service::new(Destination {
                kind: ProviderKind::Local,
                instance,
            }),
            store: None,
        }
    }
    pub fn open(root: &Path, workspace: Id) -> Result<Self, Reason> {
        let local = Self::new(Id::default());
        std::fs::create_dir_all(root).map_err(|_| Reason::Unavailable)?;
        let path = root.join("local.store");
        let destination = local.service.destination();
        let store = if path.exists() {
            Store::open(&path, destination, workspace)?
        } else {
            Store::create(&path, destination, workspace)?
        };
        Ok(Self {
            store: Some(Mutex::new(store)),
            ..local
        })
    }
    #[must_use]
    pub fn with_store(store: Store) -> Self {
        Self {
            store: Some(Mutex::new(store)),
            ..Self::new(Id::default())
        }
    }
    fn store(&self) -> Result<MutexGuard<'_, Store>, Reason> {
        self.store
            .as_ref()
            .ok_or(Reason::Unavailable)?
            .lock()
            .map_err(|_| Reason::Unavailable)
    }
}

impl Default for Local {
    fn default() -> Self {
        Self::new(Id::default())
    }
}

impl Provider for Local {
    fn destination(&self) -> Destination {
        self.service.destination()
    }
    fn provision(&mut self, plan: &Plan, platform: &mut dyn Platform) -> Result<(), Reason> {
        self.service.provision(plan, platform)
    }
    fn health(&self) -> Result<(), Reason> {
        self.service.health()?;
        if self.store.is_some() {
            self.store()?.epoch()?;
        }
        Ok(())
    }
    fn summary(&self) -> Summary {
        self.service.summary()
    }
    fn offer(&self, capability: Capability) -> Effective {
        self.service.offer(capability)
    }
    fn head(&self, _: &Context) -> Result<Option<Copy>, Reason> {
        let (revision, latest) = self.store()?.copies()?;
        Ok(latest.map(|sealed| Copy {
            revision,
            manifest: digest(&sealed),
            confirmed_at: now(),
            destination: self.destination(),
        }))
    }
    fn put(&self, ctx: &Context, chunk: &SealedChunk) -> Result<Digest, Reason> {
        self.store()?
            .write(ctx.authority, ctx.operation, chunk.bytes())?;
        Ok(chunk.digest())
    }
    fn get(&self, _: &Context, wanted: Digest) -> Result<SealedChunk, Reason> {
        SealedChunk::new(self.store()?.chunk(&wanted)?)
    }
    fn publish(&self, ctx: &Context, manifest: &SealedManifest) -> Result<Copy, Reason> {
        let store = self.store()?;
        for chunk in &manifest.chunks {
            store.chunk(chunk).map_err(|_| Reason::Corrupt)?;
        }
        let revision = store.publish_at(
            self.destination(),
            ctx.workspace,
            ctx.authority,
            ctx.expected,
            ctx.operation,
            &manifest.sealed,
        )?;
        if revision != manifest.revision {
            return Err(Reason::Conflict);
        }
        Ok(Copy {
            revision,
            manifest: manifest.digest(),
            confirmed_at: now(),
            destination: self.destination(),
        })
    }
    fn transition(&self, ctx: &Context, step: &Transition) -> Result<Receipt, Reason> {
        let receipt = self
            .store()?
            .step(ctx.workspace, ctx.authority, ctx.operation, step)?;
        Ok(Receipt {
            workspace: receipt.workspace,
            operation: receipt.operation,
            epoch: receipt.epoch,
            digest: receipt.digest,
        })
    }
    fn receipt(&self, ctx: &Context) -> Result<Option<Receipt>, Reason> {
        Ok(self
            .store()?
            .write_receipt(ctx.operation)?
            .map(|r| Receipt {
                workspace: r.workspace,
                operation: r.operation,
                epoch: r.epoch,
                digest: r.digest,
            }))
    }
    fn prune(&self, _: &Context, plan: &ApprovedPrune) -> Result<Usage, Reason> {
        let store = self.store()?;
        store.retain_verified(plan.keep as usize)?;
        Ok(usage(Resource::Storage, store.stored_bytes()?, None, None))
    }
}
