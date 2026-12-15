use super::{CloudView, Id, ProviderKind, Resource, Result, Runtime};
use orbist_cloud::{self as cloud, Reason};
use sha2::{Digest, Sha256};

fn refusal(resource: Resource) -> &'static str {
    match resource {
        Resource::Workspaces => {
            "Workspace limit reached. Review workspaces in Settings, or choose another destination"
        }
        Resource::Computers => {
            "Computer limit reached. Remove a computer in Settings, then retry pairing"
        }
        Resource::Phones => "Phone limit reached. Remove a phone in Settings, then retry pairing",
        Resource::Storage => {
            "Managed storage is full. Prune old copies or choose another destination. Local data is unchanged"
        }
        Resource::Webhooks => "Webhook allowance used. Retry after the monthly reset",
    }
}

pub(super) fn copy_id(bytes: &[u8]) -> Result<Id> {
    let hash = Sha256::digest(bytes);
    let mut head = [0; 8];
    head.copy_from_slice(&hash[..8]);
    Id::new(u64::from_be_bytes(head) >> 1).map_err(|_| "Cannot identify the copy")
}

fn refuse(reason: Reason, resource: Resource) -> &'static str {
    match reason {
        Reason::Full(full) => refusal(full),
        _ => refusal(resource),
    }
}

impl Runtime {
    pub(super) fn counted(&self, view: &CloudView) -> bool {
        self.ledger.is_some() && view.routes.primary.kind == ProviderKind::OrbistManaged
    }

    pub(super) fn reserve(&self, resource: Resource, device: Id, view: &CloudView) -> Result<bool> {
        let Some(ledger) = &self.ledger else {
            return Ok(false);
        };
        let held = ledger
            .holds(resource, device, view.workspace)
            .map_err(|_| refusal(resource))?;
        ledger
            .reserve(resource, device, view.workspace)
            .map_err(|reason| refuse(reason, resource))?;
        Ok(!held)
    }

    pub(super) fn release(&self, resource: Resource, device: Id, workspace: Id) {
        if let Some(ledger) = &self.ledger {
            ledger.release(resource, device, workspace).ok();
        }
    }

    pub(super) fn admit_account(&self, view: &CloudView) -> Result<Vec<(Resource, Id)>> {
        let mut added = Vec::new();
        let wanted = std::iter::once((Resource::Workspaces, view.workspace))
            .chain(
                view.device_names
                    .keys()
                    .map(|id| (Resource::Computers, *id)),
            )
            .chain(self.mobile_devices.keys().map(|id| (Resource::Phones, *id)));
        for (resource, device) in wanted {
            match self.reserve(resource, device, view) {
                Ok(true) => added.push((resource, device)),
                Ok(false) => {}
                Err(reason) => {
                    for (resource, device) in added {
                        self.release(resource, device, view.workspace);
                    }
                    return Err(reason);
                }
            }
        }
        Ok(added)
    }

    pub(super) fn forget_account(&self, workspace: Id, added: Vec<(Resource, Id)>) {
        for (resource, device) in added {
            self.release(resource, device, workspace);
        }
    }

    pub(super) fn managed_limits(
        &self,
        destination: cloud::Destination,
    ) -> Option<Vec<cloud::Usage>> {
        let ledger = self.ledger.as_ref()?;
        if destination.kind != ProviderKind::OrbistManaged {
            return None;
        }
        cloud::Resource::ALL
            .into_iter()
            .map(|r| ledger.usage(r))
            .collect::<std::result::Result<_, _>>()
            .ok()
    }
}

pub(super) fn reserve_copy(
    ledger: Option<&cloud::Ledger>,
    view: &CloudView,
    bytes: &[u8],
) -> Result<Option<Id>> {
    let Some(ledger) = ledger else {
        return Ok(None);
    };
    if view.routes.primary.kind != ProviderKind::OrbistManaged
        || view.sync.destination.kind != ProviderKind::OrbistManaged
    {
        return Ok(None);
    }
    let id = copy_id(bytes)?;
    let size = u64::try_from(bytes.len()).map_err(|_| refusal(Resource::Storage))?;
    ledger
        .publish(id, size, 0)
        .map_err(|reason| refuse(reason, Resource::Storage))?;
    Ok(Some(id))
}

pub(super) fn settle_copy(
    ledger: Option<&cloud::Ledger>,
    store: &cloud::Store,
    reserved: Option<Id>,
    published: bool,
) {
    let (Some(ledger), Some(id)) = (ledger, reserved) else {
        return;
    };
    let Ok(copies) = store.verified_copies() else {
        return;
    };
    let kept: Vec<Id> = copies.iter().filter_map(|b| copy_id(b).ok()).collect();
    if published {
        ledger.retain(&kept).ok();
    } else if !kept.contains(&id) {
        ledger.prune(id).ok();
    }
}
