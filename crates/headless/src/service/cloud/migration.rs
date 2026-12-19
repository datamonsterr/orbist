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
    orbist_trace::skip!("Keep prior cutover receipts available across an interrupted reverse move");
    let key = format!("{MOVE}/{}", id.get());
    let records = home.records(Scope::Engine).map_err(|_| UNAVAILABLE)?;
    let record = records
        .iter()
        .find(|r| r.key == key)
        .or_else(|| records.iter().find(|r| r.key == MOVE))
        .ok_or("No migration in progress")?;
    let entry: Journal = serde_json::from_value(record.value.clone()).map_err(|_| UNAVAILABLE)?;
    if entry.plan.id != id {
        return Err("Review the current migration");
    }
    Ok(entry)
}

pub(super) fn active(view: &CloudView) -> bool {
    orbist_trace::skip!("Read the durable move phase without emitting on idle ticks");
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
    fn pair(&self, mode: cloud::NetworkMode, d: Destination) -> Result<&cloud::Store> {
        if d.kind != cloud::ProviderKind::Local && mode.send(d.kind, || Ok(())).is_err() {
            orbist_trace::event!("network.blocked", "surface": "provider", "mode": format!("{mode:?}").to_lowercase());
            return Err(UNAVAILABLE);
        }
        let (service, store) = self.provider(d).ok_or(UNAVAILABLE)?;
        service.health().map_err(|_| UNAVAILABLE)?;
        Ok(store)
    }
    pub(super) fn apply(
        &mut self,
        home: &mut Coordinator,
        view: &mut CloudView,
        approved: &ApprovedPlan,
    ) -> Result<Reply> {
        orbist_trace::event!("cloud.move.review");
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
        &mut self,
        home: &mut Coordinator,
        view: &mut CloudView,
        id: Id,
        after: RouteChange,
    ) -> Result<Reply> {
        orbist_trace::event!("cloud.move.begin");
        if view.sync.pending > 0 {
            return Err("Finish pending sync before moving");
        }
        let plan = self
            .pair(view.network, view.routes.primary)?
            .plan(self.pair(view.network, after.primary)?, id)
            .map_err(|_| UNAVAILABLE)?;
        if plan.workspace != view.workspace {
            return Err(UNAVAILABLE);
        }
        let entry = Journal {
            plan,
            before: view.routes.clone(),
            after,
        };
        home.commit_with(
            None,
            &[put(format!("{MOVE}/{}", id.get()), view.revision, &entry)?],
        )
        .map_err(|_| UNAVAILABLE)?;
        self.moving = Some(id);
        view.migration = Some(MoveStatus {
            digest: None,
            paused: None,
            id,
            from: plan.from,
            to: plan.to,
            phase: Phase::Preflight,
        });
        Ok(Reply::Pending(id))
    }
    pub(crate) fn advance(&mut self, home: &mut Coordinator) {
        orbist_trace::skip!("Idle ticks do not emit migration events");
        if self.providers.is_empty() {
            return;
        }
        let Ok(mut view) = self.read_connected(home) else {
            return;
        };
        if !active(&view) {
            self.automatic(&view);
            return;
        }
        let Some(id) = view.migration.as_ref().map(|m| m.id) else {
            return;
        };
        if self.moving != Some(id) {
            return;
        }
        if let Err(reason) = self.resume(home, &mut view, id, false) {
            self.moving = None;
            let Ok(saved) = self.read_state(home) else {
                return;
            };
            view = saved;
            if let Some(status) = &mut view.migration {
                status.paused = Some(reason.to_owned());
            }
        }
        let Some(next) = view.revision.checked_add(1) else {
            return;
        };
        view.revision = next;
        view.proof = None;
        if let Ok(write) = put(STATE.into(), next, &view)
            && home.commit_with(None, &[write]).is_err()
        {
            orbist_trace::err!("Cannot save migration progress. Rechecking provider receipts");
        }
    }
    fn held(&self, view: &CloudView, rollback: bool, p: cloud::MovePlan) -> Vec<(Resource, Id)> {
        orbist_trace::skip!("Compute reservations released by aborting Managed cutover");
        let workspace = view.workspace;
        if rollback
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
        }
    }
    pub(super) fn resume(
        &mut self,
        home: &mut Coordinator,
        view: &mut CloudView,
        id: Id,
        rollback: bool,
    ) -> Result<Reply> {
        orbist_trace::event!("cloud.move.step","rollback":rollback);
        let entry = journal(home, id)?;
        let p = entry.plan;
        let workspace = view.workspace;
        let held = self.held(view, rollback, p);
        let status = view
            .migration
            .as_mut()
            .filter(|m| m.id == id)
            .ok_or(UNAVAILABLE)?;
        let source = self.pair(view.network, p.from)?;
        let target = self.pair(view.network, p.to)?;
        if matches!(status.phase, Phase::Cleaned | Phase::Aborted) {
            return Err("Migration closed");
        }
        if rollback && status.phase == Phase::Active {
            let reverse = plan(self, view, &entry.before)?;
            return self.begin(home, view, reverse.id, entry.before);
        }
        if rollback
            && !matches!(
                source.receipt(&p).map_err(|_| UNAVAILABLE)?,
                Some(Phase::Fenced | Phase::Active)
            )
        {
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
                .map_err(|reason| match reason {
                    cloud::Reason::Conflict => {
                        "Provider version changed. Review migration before retrying"
                    }
                    _ => "Migration paused. Verify integrity, capacity and access",
                })?;
            status.digest = Some(source.head().map_err(|_| UNAVAILABLE)?.manifest);
        }
        status.paused = None;
        let reply = Reply::Migration(status.clone());
        if status.phase == Phase::Active {
            let epoch = target.epoch().map_err(|_| UNAVAILABLE)?;
            routes(self, view, entry.after);
            if view.sync.destination == p.to
                && let Some((sync, keys, path)) = &mut self.sync
            {
                sync.moved(p.to, epoch).map_err(|_| UNAVAILABLE)?;
                sync.save(keys, path).map_err(|_| UNAVAILABLE)?;
                view.sync.last = sync.last();
            }
            self.recovery = None;
            if rollback {
                let reverse = plan(self, view, &entry.before)?;
                return self.begin(home, view, reverse.id, entry.before);
            }
        }
        self.moving = active(view).then_some(id);
        Ok(reply)
    }
    pub(super) fn cleanup(
        &self,
        home: &Coordinator,
        view: &mut CloudView,
        approved: &ApprovedPrune,
    ) -> Result<Reply> {
        orbist_trace::event!("cloud.cleanup_requested");
        let entry = journal(home, approved.id)?;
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
        let source = self.pair(view.network, approved.source)?;
        if source.receipt(&entry.plan).map_err(|_| UNAVAILABLE)? != Some(Phase::Cleaned) {
            source.cleanup(&entry.plan, true).map_err(|_| UNAVAILABLE)?;
        }
        status.phase = Phase::Cleaned;
        Ok(Reply::Done)
    }
}
