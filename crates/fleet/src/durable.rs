use orbist_store::{
    CURRENT_SCHEMA, Change, Confirmation, Export, Record, Scope, Store, StoreError,
};
use serde::{Serialize, de::DeserializeOwned};

use crate::{
    Follower, HomeMove, Link, MoveError, MoveStatus, Project, ReplicaError, Reply, Request,
    Takeover,
};

pub trait Durable: Send {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError>;

    fn records_with_prefix(&self, scope: Scope, prefix: &str) -> Result<Vec<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only default prefix scan");
        Ok(self
            .records(scope)?
            .into_iter()
            .filter(|record| record.key.starts_with(prefix))
            .collect())
    }

    fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only default store lookup");
        Ok(self
            .records(scope)?
            .into_iter()
            .find(|record| record.key == key))
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError>;

    fn export(&self, scopes: &[Scope]) -> Result<Export, ReplicaError> {
        orbist_trace::event!("store.export", "scopes": scopes.len());
        let mut records = Vec::new();
        for scope in scopes {
            records.extend(self.records(*scope)?);
        }
        Ok(Export {
            schema: CURRENT_SCHEMA,
            records,
        })
    }

    fn retain(
        &mut self,
        scope: Scope,
        older_than: u64,
        confirmation: Confirmation<'_>,
    ) -> Result<usize, ReplicaError> {
        orbist_trace::event!("store.retain", "older_than": older_than);
        if confirmation != Confirmation::Retain(scope, older_than) {
            return Err(StoreError::Unconfirmed.into());
        }
        let expired: Vec<Change> = self
            .records(scope)?
            .into_iter()
            .filter(|record| record.updated_at < older_than)
            .map(|record| Change::Delete {
                scope,
                key: record.key,
            })
            .collect();
        self.record(&expired)?;
        Ok(expired.len())
    }

    fn reset(
        &mut self,
        scopes: &[Scope],
        confirmation: Confirmation<'_>,
    ) -> Result<(), ReplicaError> {
        orbist_trace::event!("store.reset", "scopes": scopes.len());
        if confirmation != Confirmation::Reset(scopes) {
            return Err(StoreError::Unconfirmed.into());
        }
        let mut changes = Vec::new();
        for scope in scopes {
            for record in self.records(*scope)? {
                changes.push(Change::Delete {
                    scope: *scope,
                    key: record.key,
                });
            }
        }
        self.record(&changes)
    }

    fn confirms_authority(&self, term: u64) -> bool {
        orbist_trace::skip!("Read-only publication check for non-replicated storage");
        self.authority() == Some(term)
    }

    fn copy_status(&self) -> (Option<u64>, bool) {
        orbist_trace::skip!("Read-only replica status for the fleet view");
        (None, false)
    }

    fn standby_status(&self) -> Option<orbist_protocol::fleet::StandbyView> {
        orbist_trace::skip!("Read-only standby status for non-replicated storage");
        None
    }

    fn authority(&self) -> Option<u64> {
        Some(0)
    }

    fn redirect(&self) -> String {
        orbist_trace::skip!("Read-only successor redirect for non-replicated storage");
        String::new()
    }

    fn start_home_move(
        &mut self,
        _id: &str,
        _source: &str,
        _target: &str,
        _projects: &[Project],
        _now: u64,
    ) -> Result<HomeMove, MoveError> {
        orbist_trace::skip!("Home move requires a replicated fleet");
        Err(MoveError::Refused(
            "home move requires a replicated fleet".to_owned(),
        ))
    }

    fn advance_home_move(
        &mut self,
        _id: &str,
        _projects: &[Project],
        _now: u64,
    ) -> Result<HomeMove, MoveError> {
        orbist_trace::skip!("Home move requires a replicated fleet");
        Err(MoveError::Refused(
            "home move requires a replicated fleet".to_owned(),
        ))
    }

    fn cancel_home_move(&mut self, id: &str) -> Result<(), MoveError> {
        orbist_trace::event!("fleet.home_move_cancelled", "id": id);
        let Some(mut moving) = HomeMove::load(self, id)? else {
            return Err(MoveError::Refused("unknown home move".to_owned()));
        };
        moving.cancel(self)
    }

    fn manual_takeover(&mut self, confirmed: bool) -> Result<u64, ReplicaError> {
        orbist_trace::skip!("Manual takeover requires a replicated standby");
        if !confirmed {
            return Err(ReplicaError::Unconfirmed);
        }
        Err(ReplicaError::NotLeader)
    }

    fn planned_takeover(&mut self, _target: &str) -> Result<(), ReplicaError> {
        orbist_trace::skip!("Planned takeover requires a replicated fleet");
        Err(ReplicaError::NotLeader)
    }

    fn appoint_standby(&mut self, _node: &str) -> Result<(), ReplicaError> {
        orbist_trace::skip!("Appointing a standby requires a replicated fleet");
        Err(ReplicaError::NotLeader)
    }

    fn appoint_witness(&mut self, _node: &str) -> Result<(), ReplicaError> {
        orbist_trace::skip!("Appointing a witness requires a replicated fleet");
        Err(ReplicaError::NotLeader)
    }
}

impl Durable for Store {
    fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only store lookup");
        Ok(Store::lookup(self, scope, key)?)
    }

    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        Ok(Store::records(self, scope)?)
    }

    fn records_with_prefix(&self, scope: Scope, prefix: &str) -> Result<Vec<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only store prefix scan");
        Ok(Store::records_with_prefix(self, scope, prefix)?)
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        Ok(self.apply(changes)?)
    }

    fn export(&self, scopes: &[Scope]) -> Result<Export, ReplicaError> {
        orbist_trace::event!("store.export", "scopes": scopes.len());
        Ok(Store::export(self, scopes)?)
    }

    fn retain(
        &mut self,
        scope: Scope,
        older_than: u64,
        confirmation: Confirmation<'_>,
    ) -> Result<usize, ReplicaError> {
        orbist_trace::event!("store.retain", "older_than": older_than);
        Ok(Store::retain(self, scope, older_than, confirmation)?)
    }

    fn reset(
        &mut self,
        scopes: &[Scope],
        confirmation: Confirmation<'_>,
    ) -> Result<(), ReplicaError> {
        orbist_trace::event!("store.reset", "scopes": scopes.len());
        Ok(Store::reset(self, scopes, confirmation)?)
    }
}

pub struct Replicated<F = Link> {
    home: Link,
    peers: Vec<F>,
}

impl<F> Replicated<F> {
    #[must_use]
    pub fn new(home: Link, peers: Vec<F>) -> Self {
        Self { home, peers }
    }
}

impl<F: Follower> Replicated<F> {
    pub(crate) fn receiver(&self, id: &str) -> Option<&dyn Follower> {
        orbist_trace::skip!("Read-only lookup keeps receiver in the replication quorum");
        self.peers
            .iter()
            .find(|p| p.id() == id)
            .map(|p| p as &dyn Follower)
    }
    pub fn hand_off(&mut self, target: &mut impl Follower) -> Result<(), ReplicaError> {
        self.home.lock().hand_off(target)
    }
}

impl<F: Follower + Send> Durable for Replicated<F> {
    fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only replicated store lookup");
        self.home.lock().lookup(scope, key)
    }

    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        self.home.lock().records(scope)
    }

    fn records_with_prefix(&self, scope: Scope, prefix: &str) -> Result<Vec<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only replicated store prefix scan");
        self.home.lock().records_with_prefix(scope, prefix)
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        self.home.lock().submit(changes, &mut self.peers)
    }

    fn copy_status(&self) -> (Option<u64>, bool) {
        orbist_trace::skip!("Read-only replica status for the fleet view");
        self.home.lock().copy_status()
    }

    fn standby_status(&self) -> Option<orbist_protocol::fleet::StandbyView> {
        orbist_trace::skip!("Read-only standby status from the local replica");
        Some(self.home.lock().standby_status())
    }

    fn confirms_authority(&self, term: u64) -> bool {
        orbist_trace::skip!(
            "Reads the confirmation the replication heartbeat keeps without calling peers"
        );
        self.home.lock().confirms(term)
    }

    fn authority(&self) -> Option<u64> {
        self.home.lock().authority()
    }

    fn redirect(&self) -> String {
        orbist_trace::skip!("Read-only successor redirect from the local replica");
        let replica = self.home.lock();
        if replica.authority().is_some() || replica.redirect() == replica.id() {
            String::new()
        } else {
            replica.redirect().to_owned()
        }
    }

    fn start_home_move(
        &mut self,
        id: &str,
        source: &str,
        target: &str,
        projects: &[Project],
        now: u64,
    ) -> Result<HomeMove, MoveError> {
        orbist_trace::event!("fleet.home_move_started", "id": id, "target": target);
        if source == target {
            return Err(MoveError::Refused(
                "choose another computer as the destination".to_owned(),
            ));
        }
        if self.receiver(target).is_none() {
            return Err(MoveError::Unreachable);
        }
        let mut moving = HomeMove::start(self, id, source, target)?;
        moving.drive_with(self, None, projects, now)?;
        Ok(moving)
    }

    fn advance_home_move(
        &mut self,
        id: &str,
        projects: &[Project],
        now: u64,
    ) -> Result<HomeMove, MoveError> {
        orbist_trace::event!("fleet.home_move_advanced", "id": id);
        let Some(mut moving) = HomeMove::load(self, id)? else {
            return Err(MoveError::Refused("unknown home move".to_owned()));
        };
        if moving.status != MoveStatus::Active {
            return Ok(moving);
        }
        if self.receiver(&moving.target).is_none() {
            moving.cancel(self)?;
            return Err(MoveError::Unreachable);
        }
        moving.drive_with(self, None, projects, now)?;
        Ok(moving)
    }

    fn cancel_home_move(&mut self, id: &str) -> Result<(), MoveError> {
        orbist_trace::event!("fleet.home_move_cancelled", "id": id);
        let Some(mut moving) = HomeMove::load(self, id)? else {
            return Err(MoveError::Refused("unknown home move".to_owned()));
        };
        moving.cancel(self)
    }

    fn manual_takeover(&mut self, confirmed: bool) -> Result<u64, ReplicaError> {
        orbist_trace::event!("fleet.manual_takeover", "confirmed": confirmed);
        if !confirmed {
            return Err(ReplicaError::Unconfirmed);
        }
        let (generation, prior) = {
            let replica = self.home.lock();
            if replica.authority().is_some()
                || !replica
                    .topology()
                    .data_voters
                    .iter()
                    .any(|v| v == replica.id())
            {
                return Err(ReplicaError::NotLeader);
            }
            (
                replica.generation().saturating_add(1),
                replica.leader().to_owned(),
            )
        };
        let fence = self
            .peers
            .iter()
            .filter(|peer| peer.id() == prior)
            .find_map(|peer| match peer.call(Request::Fence { generation }) {
                Some(Reply::Fenced(Some(receipt))) => Some(crate::Fence::Receipt(receipt)),
                _ => None,
            });
        self.home
            .lock()
            .take_over(Takeover::Manual { confirmed }, fence.as_ref())
    }

    fn planned_takeover(&mut self, target: &str) -> Result<(), ReplicaError> {
        orbist_trace::event!("fleet.planned_takeover", "target": target);
        let Some(index) = self.peers.iter().position(|peer| peer.id() == target) else {
            return Err(ReplicaError::Unreplicated);
        };
        let mut peer = self.peers.swap_remove(index);
        let result = self.home.lock().hand_off(&mut peer);
        self.peers.push(peer);
        result
    }

    fn appoint_standby(&mut self, node: &str) -> Result<(), ReplicaError> {
        orbist_trace::event!("fleet.standby_appointed", "node": node);
        self.home.lock().readmit(node, &mut self.peers)
    }

    fn appoint_witness(&mut self, node: &str) -> Result<(), ReplicaError> {
        orbist_trace::event!("fleet.witness_appointed", "node": node);
        self.home.lock().appoint_witness(node, &mut self.peers)
    }
}

pub(crate) fn put<V: Serialize>(
    scope: Scope,
    key: &str,
    value: &V,
    updated_at: u64,
) -> Result<Change, ReplicaError> {
    Ok(Change::Put(Record {
        scope,
        key: key.to_owned(),
        updated_at,
        value: serde_json::to_value(value)?,
    }))
}

pub(crate) fn find<V: DeserializeOwned>(
    source: &(impl Durable + ?Sized),
    scope: Scope,
    key: &str,
) -> Result<Option<V>, ReplicaError> {
    orbist_trace::skip!("Read-only typed record lookup");
    source
        .lookup(scope, key)?
        .map(|record| serde_json::from_value(record.value))
        .transpose()
        .map_err(Into::into)
}
