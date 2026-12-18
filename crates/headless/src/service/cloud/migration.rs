use super::{
    ApprovedPlan, ApprovedPrune, Capability, Category, CloudView, Destination, Id, MoveStatus,
    Phase, Provider, Reply, Resource, Result, RouteChange, Runtime, STATE, cloud, effective, plan,
    put,
};
use orbist_fleet::Coordinator;
use orbist_store::Scope;
use serde::{Deserialize, Serialize};

const MOVE: &str = "personal-cloud/move";
const UNAVAILABLE: &str = "Reconnect both stores and verify access before resuming";
#[derive(Serialize, Deserialize)]
struct Journal {
    plan: cloud::MovePlan,
    before: RouteChange,
    after: RouteChange,
}

fn journal(home: &Coordinator, id: Id) -> Result<Journal> {
    let record = home
        .records(Scope::Engine)
        .map_err(|_| UNAVAILABLE)?
        .into_iter()
        .find(|r| r.key == MOVE)
        .ok_or("No migration in progress")?;
    let entry: Journal = serde_json::from_value(record.value).map_err(|_| UNAVAILABLE)?;
    if entry.plan.id != id {
        return Err("Review the current migration");
    }
    Ok(entry)
}

fn active(view: &CloudView) -> bool {
    view.migration
        .as_ref()
        .is_some_and(|m| !matches!(m.phase, Phase::Active | Phase::Aborted | Phase::Cleaned))
}

fn routes(runtime: &Runtime, view: &mut CloudView, next: RouteChange) {
    let destination = next
        .overrides
        .get(&Capability::Sync)
        .copied()
        .unwrap_or(next.primary);
    if destination != view.sync.destination {
        view.sync.destination = destination;
        view.sync.last = None;
        view.sync.policy.edits = None;
        view.sync.policy.secrets = None;
        view.sync.categories.retain(|c| *c != Category::RawEdits);
    }
    view.routes = next;
    view.effective = effective(runtime, &view.routes);
}

impl Runtime {
    fn pair(&self, d: Destination) -> Result<&cloud::Store> {
        let (service, store) = self.provider(d).ok_or(UNAVAILABLE)?;
        service.health().map_err(|_| UNAVAILABLE)?;
        Ok(store)
    }
    pub(super) fn apply(
        &self,
        home: &mut Coordinator,
        view: &mut CloudView,
        approved: &ApprovedPlan,
    ) -> Result<Reply> {
        if active(view) {
            return Err("Finish the current migration first");
        }
        let review = plan(self, view, &approved.routes)?;
        if approved.id != review.id {
            return Err("Review the destination again");
        }
        if review.changed.iter().any(|c| {
            c.status.is_err() && !(c.inherited && c.status == Err(cloud::Reason::Unsupported))
        }) {
            return Err("Connect the provider and grant the listed scopes first");
        }
        if approved.routes.primary.kind != cloud::ProviderKind::Local
            && view
                .network
                .send(approved.routes.primary.kind, || Ok(()))
                .is_err()
        {
            orbist_trace::event!(
                "network.blocked",
                "surface": "provider",
                "mode": format!("{:?}", view.network).to_lowercase()
            );
            return Err(if view.network == orbist_cloud::NetworkMode::Offline {
                "Offline mode blocks network providers"
            } else {
                "Privacy mode disables Orbist-operated services"
            });
        }
        if approved.routes.primary == view.routes.primary {
            routes(self, view, approved.routes.clone());
            return Ok(Reply::Done);
        }
        let added = if approved.routes.primary.kind == cloud::ProviderKind::OrbistManaged {
            self.admit_account(view)?
        } else {
            Vec::new()
        };
        let started = self.begin(home, view, approved.id, approved.routes.clone());
        if started.is_err() {
            self.forget_account(view.workspace, added);
        }
        started
    }
    fn begin(
        &self,
        home: &mut Coordinator,
        view: &mut CloudView,
        id: Id,
        after: RouteChange,
    ) -> Result<Reply> {
        if view.sync.pending > 0 {
            return Err("Finish pending sync before moving");
        }
        let plan = self
            .pair(view.routes.primary)?
            .plan(self.pair(after.primary)?, id)
            .map_err(|_| UNAVAILABLE)?;
        if plan.workspace != view.workspace {
            return Err(UNAVAILABLE);
        }
        let entry = Journal {
            plan,
            before: view.routes.clone(),
            after,
        };
        home.commit_with(None, &[put(MOVE.into(), view.revision, &entry)?])
            .map_err(|_| UNAVAILABLE)?;
        view.migration = Some(MoveStatus {
            id,
            from: plan.from,
            to: plan.to,
            phase: Phase::Preflight,
        });
        Ok(Reply::Pending(id))
    }
    pub(crate) fn advance(&self, home: &mut Coordinator) {
        if self.providers.is_empty() {
            return;
        }
        let Ok(mut view) = self.read(home) else {
            return;
        };
        if !active(&view) {
            return;
        }
        let Some(id) = view.migration.as_ref().map(|m| m.id) else {
            return;
        };
        if self.resume(home, &mut view, id, false).is_err() {
            return;
        }
        let Some(next) = view.revision.checked_add(1) else {
            return;
        };
        view.revision = next;
        view.proof = None;
        if let Ok(write) = put(STATE.into(), next, &view)
            && home.commit_with(None, &[write]).is_err()
        {
            eprintln!("Cannot save migration progress. Rechecking provider receipts");
        }
    }
    pub(super) fn resume(
        &self,
        home: &mut Coordinator,
        view: &mut CloudView,
        id: Id,
        rollback: bool,
    ) -> Result<Reply> {
        let entry = journal(home, id)?;
        let p = entry.plan;
        if (p.from.kind != cloud::ProviderKind::Local
            && view.network.send(p.from.kind, || Ok(())).is_err())
            || (p.to.kind != cloud::ProviderKind::Local
                && view.network.send(p.to.kind, || Ok(())).is_err())
        {
            orbist_trace::event!(
                "network.blocked",
                "surface": "provider",
                "mode": format!("{:?}", view.network).to_lowercase()
            );
            return Err(UNAVAILABLE);
        }
        let workspace = view.workspace;
        let held: Vec<(Resource, Id)> = if rollback
            && p.to.kind == cloud::ProviderKind::OrbistManaged
            && view.routes.primary.kind != cloud::ProviderKind::OrbistManaged
        {
            view.device_names
                .keys()
                .map(|id| (Resource::Computers, *id))
                .chain(self.mobile_devices.keys().map(|id| (Resource::Phones, *id)))
                .chain([(Resource::Workspaces, workspace)])
                .collect()
        } else {
            Vec::new()
        };
        let status = view
            .migration
            .as_mut()
            .filter(|m| m.id == id)
            .ok_or(UNAVAILABLE)?;
        let source = self.pair(p.from)?;
        let target = self.pair(p.to)?;
        if rollback && status.phase == Phase::Active {
            let reverse = plan(self, view, &entry.before)?;
            return self.begin(home, view, reverse.id, entry.before);
        }
        if rollback {
            if source
                .receipt(&p)
                .map_err(|_| UNAVAILABLE)?
                .is_some_and(|phase| phase != Phase::Aborted)
            {
                source
                    .abort(target, &p)
                    .map_err(|_| "Source fenced. Finish activation before reversing")?;
            }
            status.phase = Phase::Aborted;
            self.forget_account(workspace, held);
        } else {
            let offer = self
                .provider(p.to)
                .ok_or(UNAVAILABLE)?
                .0
                .offer(cloud::Capability::Sync);
            offer.status.map_err(|_| UNAVAILABLE)?;
            let capacity = offer
                .limits
                .iter()
                .find(|l| l.resource == Resource::Storage)
                .map_or(u64::MAX, |l| l.limit.saturating_sub(l.used));
            status.phase = source
                .advance(
                    target,
                    &p,
                    &p,
                    &cloud::Access {
                        allowed: true,
                        capacity,
                    },
                    &mut cloud::Direct,
                )
                .map_err(|_| "Migration paused. Verify integrity, capacity and access")?;
        }
        let reply = Reply::Migration(status.clone());
        if status.phase == Phase::Active {
            routes(self, view, entry.after);
        }
        Ok(reply)
    }
    pub(super) fn cleanup(
        &self,
        home: &Coordinator,
        view: &mut CloudView,
        approved: &ApprovedPrune,
    ) -> Result<Reply> {
        let entry = journal(home, approved.id)?;
        if approved.source.kind != cloud::ProviderKind::Local
            && view.network.send(approved.source.kind, || Ok(())).is_err()
        {
            orbist_trace::event!(
                "network.blocked",
                "surface": "provider",
                "mode": format!("{:?}", view.network).to_lowercase()
            );
            return Err(UNAVAILABLE);
        }
        let status = view
            .migration
            .as_mut()
            .filter(|m| {
                m.id == approved.id
                    && m.phase == Phase::Active
                    && m.from == approved.source
                    && m.to == view.routes.primary
            })
            .ok_or("Confirm the retained source for the current migration")?;
        let source = self.pair(approved.source)?;
        if source.receipt(&entry.plan).map_err(|_| UNAVAILABLE)? != Some(Phase::Cleaned) {
            source.cleanup(&entry.plan, true).map_err(|_| UNAVAILABLE)?;
        }
        status.phase = Phase::Cleaned;
        Ok(Reply::Done)
    }
}
