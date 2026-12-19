use std::{
    collections::{BTreeMap, BTreeSet},
    net::SocketAddr,
    time::Duration,
};

use orbist_domain::tasks::AttemptRef;
use orbist_protocol::{
    Advertisement, AttemptReport, AttemptState, DEVICE_CONTROL, DriverReport, HealthReport,
    Heartbeat, HomePin, IdentityProof, Message, NodeKey, PairingAccept, PairingOffer, PeerIdentity,
    Progress, ProtocolError, ProtocolVersion, Refusal, Role, Timestamp, Transcript,
    fleet::DiscoveredDevice, negotiate, nonce, version_skew_detail,
};
use orbist_store::{Change, Record, Scope, StoreError};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

use crate::{
    ATTEMPT_WITHDRAWAL, CAPABILITIES, Durable, HomeMove, MoveError, PROGRESS_STEPS, Project,
    ReplicaError,
    persisted::{self, Member, OfferRecord},
};

use orbist_protocol::workload::{Event, Order};

mod dispatch;
pub mod enrollment;

use dispatch::WorkerProfile;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Execution {
    pub order: Order,
    pub events: Vec<Event>,
    pub stop_requested: bool,
    pub parent_notified: bool,
}

const MOVED: &str = "moved";

pub(crate) const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<Box<Execution>>,
    pub node: NodeKey,
    pub state: AttemptState,
    pub progress: Option<Progress>,
    #[serde(default)]
    pub offered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    Online,
    Offline,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberStatus {
    pub role: Role,
    pub liveness: Liveness,
    pub last_seen: Timestamp,
    pub free_slots: u32,
    pub running: Vec<AttemptRef>,
}

pub struct Session {
    peer: PeerIdentity,
    nonce: [u8; 32],
    authenticated: bool,
    capabilities: BTreeSet<String>,
    offered: BTreeSet<AttemptRef>,
    reconcile: BTreeSet<AttemptRef>,
}

impl Session {
    #[must_use]
    pub fn challenge(&self) -> Message {
        Message::Challenge { nonce: self.nonce }
    }
}

pub struct Coordinator {
    identity: PeerIdentity,
    address: SocketAddr,
    offers: BTreeMap<[u8; 32], OfferRecord>,
    members: BTreeMap<NodeKey, Member>,
    assignments: BTreeMap<AttemptRef, Assignment>,
    store: Option<Box<dyn Durable>>,
    standbys: Vec<HomePin>,
    clock: Timestamp,
    drivers: BTreeMap<NodeKey, (PeerIdentity, Vec<DriverReport>)>,
    profiles: BTreeMap<NodeKey, WorkerProfile>,
    discovered: Vec<DiscoveredDevice>,
    pending_health: Vec<(NodeKey, HealthReport)>,
}

fn infer_route(address: Option<SocketAddr>) -> String {
    orbist_trace::skip!("Pure route label derivation from an optional socket address");
    let Some(address) = address else {
        return String::new();
    };
    match address.ip() {
        std::net::IpAddr::V4(v4) if matches!(v4.octets(), [100, 64..=127, _, _]) => {
            "Tailscale".to_owned()
        }
        std::net::IpAddr::V6(v6) if matches!(v6.segments(), [0xfd7a, 0x115c, 0xa1e0, ..]) => {
            "Tailscale".to_owned()
        }
        _ => "Direct".to_owned(),
    }
}

impl Coordinator {
    pub(crate) fn at_capacity(&self, node: &NodeKey, cap: usize) -> bool {
        orbist_trace::skip!("Compare latest worker heartbeat against its installed cap");
        self.members
            .get(node)
            .is_some_and(|member| member.running.len() >= cap)
    }

    #[must_use]
    pub fn new(identity: PeerIdentity, address: SocketAddr) -> Self {
        orbist_trace::skip!("Pure coordinator constructor");
        Self {
            identity,
            address,
            offers: BTreeMap::new(),
            members: BTreeMap::new(),
            assignments: BTreeMap::new(),
            store: None,
            standbys: Vec::new(),
            clock: Timestamp(0),
            drivers: BTreeMap::new(),
            profiles: BTreeMap::new(),
            discovered: Vec::new(),
            pending_health: Vec::new(),
        }
    }

    pub fn restore(
        identity: PeerIdentity,
        address: SocketAddr,
        store: impl Durable + 'static,
    ) -> Result<Self, ReplicaError> {
        let mut coordinator = Self::new(identity, address);
        coordinator.offers = persisted::offers(&store)?;
        coordinator.members = persisted::members(&store)?;
        coordinator.assignments = persisted::assignments(&store)?;
        coordinator.store = Some(Box::new(store));
        Ok(coordinator)
    }

    pub fn set_standbys(&mut self, standbys: Vec<HomePin>) {
        self.standbys = standbys;
    }

    fn generation(&self) -> Result<u64, Refusal> {
        self.store
            .as_ref()
            .map_or(Some(0), |store| store.authority())
            .ok_or(Refusal::StaleGeneration)
    }

    fn welcome(&self, advertisement: Advertisement, role: Role) -> Result<Message, Refusal> {
        Ok(Message::Welcome {
            advertisement,
            role,
            generation: self.generation()?,
            standbys: self.standbys.clone(),
        })
    }

    pub fn issue_offer(
        &mut self,
        device_name: &str,
        role: Role,
        expires_at: Timestamp,
    ) -> Result<PairingOffer, CoordinatorError> {
        self.issue_offer_to(device_name, role, expires_at, None)
    }

    pub fn issue_offer_to(
        &mut self,
        device_name: &str,
        role: Role,
        expires_at: Timestamp,
        pin: Option<NodeKey>,
    ) -> Result<PairingOffer, CoordinatorError> {
        let offer = PairingOffer {
            offer_id: nonce().map_err(CoordinatorError::Failed)?,
            secret: nonce().map_err(CoordinatorError::Failed)?,
            device_name: device_name.to_owned(),
            role,
            expires_at,
            home: HomePin {
                identity: self.identity.clone(),
                address: self.address,
            },
        };
        let record = OfferRecord {
            offer_id: offer.offer_id,
            secret_digest: persisted::digest(&offer.secret),
            device_name: offer.device_name.clone(),
            role,
            expires_at,
            pin,
            used_by: None,
        };
        self.commit(&[record.change(expires_at)?])?;
        self.offers.insert(offer.offer_id, record);
        Ok(offer)
    }

    pub fn revoke_offer(&mut self, id: &[u8; 32]) -> Result<(), Refusal> {
        let offer = self.offers.get(id).ok_or(Refusal::UnknownCredential)?;
        if offer.used_by.is_some() {
            return Err(Refusal::CredentialReused);
        }
        let key = serde_json::to_string(id).map_err(unavailable)?;
        self.commit(&[Change::Delete {
            scope: Scope::Credentials,
            key,
        }])
        .map_err(unavailable)?;
        self.offers.remove(id);
        Ok(())
    }

    pub fn open(&self, peer: PeerIdentity) -> Result<Session, CoordinatorError> {
        if peer.tailnet_id != self.identity.tailnet_id {
            return Err(CoordinatorError::Refused(Refusal::ForeignTailnet));
        }
        Ok(Session {
            peer,
            nonce: nonce().map_err(CoordinatorError::Failed)?,
            authenticated: false,
            capabilities: BTreeSet::new(),
            offered: BTreeSet::new(),
            reconcile: BTreeSet::new(),
        })
    }

    pub fn receive(
        &mut self,
        session: &mut Session,
        message: Message,
        now: Timestamp,
    ) -> Result<Message, Refusal> {
        orbist_trace::skip!("Delegates to receive_detailed which records the message");
        self.receive_detailed(session, message, now)
            .map_err(|refusal| refusal.reason)
    }

    pub(crate) fn receive_detailed(
        &mut self,
        session: &mut Session,
        message: Message,
        now: Timestamp,
    ) -> Result<Message, WireRefusal> {
        orbist_trace::event!("coordinator.message_received", "node": session.peer.node_key.0.clone());
        self.generation()?;
        self.clock = self.clock.max(now);
        match message {
            Message::PairingAccept(accept) => self.enroll(session, &accept, now),
            Message::Hello {
                role,
                advertisement,
                proof,
            } => self.authenticate(session, role, &advertisement, &proof, now),
            Message::Heartbeat(heartbeat) => {
                self.heartbeat(session, heartbeat, now)?;
                Ok(self.next_for(session))
            }
            Message::AssignmentAck { attempt, accepted } => {
                self.check_session(session)?;
                self.acknowledge(&session.peer.node_key, &attempt, accepted)?;
                Ok(self.next_for(session))
            }
            Message::ReconcileResponse { reports } => {
                self.check_session(session)?;
                self.reconcile(&session.peer.node_key, reports)?;
                Ok(self.next_for(session))
            }
            Message::ProgressRequest { attempt, steps } => {
                self.check_session(session)?;
                self.progress(session, attempt, steps)
                    .map_err(WireRefusal::from)
            }
            Message::ControlReport {
                id,
                failure,
                outcome,
            } => {
                self.check_session(session)?;
                self.settle_control(&session.peer.node_key, id, failure, outcome)
                    .map_err(unavailable)?;
                Ok(self.next_for(session))
            }
            Message::DriversFound { drivers } => {
                self.check_session(session)?;
                let reported = (session.peer.clone(), drivers);
                self.drivers.insert(session.peer.node_key.clone(), reported);
                Ok(self.next_for(session))
            }
            Message::WorkPoll(poll) => self
                .work_poll(session, *poll, now)
                .map_err(WireRefusal::from),
            Message::WorkBatch(_) => Err(Refusal::OutOfScope.into()),
            Message::ProgressReport { .. }
            | Message::Control(_)
            | Message::Challenge { .. }
            | Message::Welcome { .. }
            | Message::NotLeader { .. }
            | Message::Refused { .. }
            | Message::AssignmentWithdrawn { .. }
            | Message::AssignmentOffer { .. }
            | Message::ReconcileRequest { .. }
            | Message::Idle => Err(Refusal::Unauthenticated.into()),
        }
    }

    pub fn driver_reports(&self) -> impl Iterator<Item = (&PeerIdentity, &[DriverReport])> {
        self.drivers
            .values()
            .map(|(peer, drivers)| (peer, drivers.as_slice()))
    }

    pub fn assign(&mut self, node: &NodeKey, attempt: AttemptRef) -> Result<(), Refusal> {
        self.commit_with(Some((node, attempt)), &[])
    }

    pub fn commit_with(
        &mut self,
        assignment: Option<(&NodeKey, AttemptRef)>,
        records: &[Change],
    ) -> Result<(), Refusal> {
        let changed = match assignment {
            Some((node, attempt)) => self.bind(node, attempt)?,
            None => Vec::new(),
        };
        self.put_assignments(changed, records)
    }

    pub fn reassign_unoffered(
        &mut self,
        node: &NodeKey,
        attempt: &AttemptRef,
        records: &[Change],
    ) -> Result<(), Refusal> {
        match self.assignments.get(attempt) {
            Some(held) if held.offered || held.state != AttemptState::Pending => {
                return Err(Refusal::AttemptAlreadyAssigned);
            }
            Some(_) => {}
            None => return Err(Refusal::OutOfScope),
        }
        let previous = self.assignments.remove(attempt);
        let result = self
            .bind(node, attempt.clone())
            .and_then(|changed| self.put_assignments(changed, records));
        if result.is_err()
            && let Some(previous) = previous
        {
            self.assignments.insert(attempt.clone(), previous);
        }
        result
    }

    pub fn release_unoffered(
        &mut self,
        node: &NodeKey,
        attempt: &AttemptRef,
    ) -> Result<(), Refusal> {
        let held = self.assignments.get(attempt).ok_or(Refusal::OutOfScope)?;
        if held.node != *node {
            return Err(Refusal::OutOfScope);
        }
        if held.offered || held.state != AttemptState::Pending {
            return Err(Refusal::AttemptAlreadyAssigned);
        }
        let change = persisted::unbinding(attempt).map_err(unavailable)?;
        self.commit(&[change]).map_err(unavailable)?;
        self.assignments.remove(attempt);
        Ok(())
    }

    pub fn supersede(
        &mut self,
        prior: &AttemptRef,
        node: &NodeKey,
        attempt: AttemptRef,
        records: &[Change],
    ) -> Result<(), Refusal> {
        let mut withdrawn = self
            .assignments
            .get(prior)
            .filter(|held| !held.state.is_final())
            .ok_or(Refusal::OutOfScope)?
            .clone();
        withdrawn.state = AttemptState::Failed {
            reason: MOVED.to_owned(),
        };
        let mut changed = self.bind(node, attempt)?;
        changed.push((prior.clone(), withdrawn));
        self.put_assignments(changed, records)
    }

    #[must_use]
    pub fn copy_status(&self) -> (Option<u64>, bool) {
        orbist_trace::skip!("Read-only replica status for the fleet view");
        self.store
            .as_ref()
            .map_or((None, false), |store| store.copy_status())
    }

    #[must_use]
    pub fn redirect(&self) -> String {
        orbist_trace::skip!("Read-only successor redirect for the fleet view");
        self.store
            .as_ref()
            .map_or_else(String::new, |store| store.redirect())
    }

    pub fn home_moves(&self) -> Result<Vec<HomeMove>, ReplicaError> {
        orbist_trace::skip!("Read-only listing of stored home moves");
        match self.store.as_deref() {
            Some(store) => HomeMove::list(store),
            None => Ok(Vec::new()),
        }
    }

    pub fn start_home_move(
        &mut self,
        id: &str,
        target: &str,
        projects: &[Project],
        now: u64,
    ) -> Result<HomeMove, MoveError> {
        orbist_trace::event!("coordinator.home_move_started", "id": id, "target": target);
        let source = self.identity.device_name.clone();
        match self.store.as_deref_mut() {
            Some(store) => store.start_home_move(id, &source, target, projects, now),
            None => Err(MoveError::Refused(
                "home move requires durable storage".to_owned(),
            )),
        }
    }

    pub fn advance_home_move(
        &mut self,
        id: &str,
        projects: &[Project],
        now: u64,
    ) -> Result<HomeMove, MoveError> {
        orbist_trace::event!("coordinator.home_move_advanced", "id": id);
        match self.store.as_deref_mut() {
            Some(store) => store.advance_home_move(id, projects, now),
            None => Err(MoveError::Refused(
                "home move requires durable storage".to_owned(),
            )),
        }
    }

    pub fn finish_home_move(&mut self, moving: &mut HomeMove) -> Result<(), MoveError> {
        orbist_trace::event!("coordinator.home_move_finished","id":&moving.id);
        moving.finish(self.store.as_deref_mut().ok_or(MoveError::Unreachable)?)
    }

    pub fn cancel_home_move(&mut self, id: &str) -> Result<(), MoveError> {
        orbist_trace::event!("coordinator.home_move_cancelled", "id": id);
        match self.store.as_deref_mut() {
            Some(store) => store.cancel_home_move(id),
            None => Err(MoveError::Refused(
                "home move requires durable storage".to_owned(),
            )),
        }
    }

    pub fn manual_takeover(&mut self, confirmed: bool) -> Result<u64, ReplicaError> {
        orbist_trace::event!("coordinator.manual_takeover", "confirmed": confirmed);
        match self.store.as_deref_mut() {
            Some(store) => store.manual_takeover(confirmed),
            None => Err(ReplicaError::NotLeader),
        }
    }

    pub fn planned_takeover(&mut self, target: &str) -> Result<(), ReplicaError> {
        orbist_trace::event!("coordinator.planned_takeover", "target": target);
        match self.store.as_deref_mut() {
            Some(store) => store.planned_takeover(target),
            None => Err(ReplicaError::NotLeader),
        }
    }

    pub fn appoint_standby(&mut self, node: &str) -> Result<(), ReplicaError> {
        orbist_trace::event!("coordinator.standby_appointed", "node": node);
        match self.store.as_deref_mut() {
            Some(store) => store.appoint_standby(node),
            None => Err(ReplicaError::NotLeader),
        }
    }

    pub fn appoint_witness(&mut self, node: &str) -> Result<(), ReplicaError> {
        orbist_trace::event!("coordinator.witness_appointed", "node": node);
        match self.store.as_deref_mut() {
            Some(store) => store.appoint_witness(node),
            None => Err(ReplicaError::NotLeader),
        }
    }

    #[must_use]
    pub fn standby_status(&self) -> Option<orbist_protocol::fleet::StandbyView> {
        orbist_trace::skip!("Read-only standby status for the Devices board");
        self.store.as_ref().and_then(|store| store.standby_status())
    }

    #[must_use]
    pub fn address(&self) -> SocketAddr {
        orbist_trace::skip!("Read-only coordinator listen address for display");
        self.address
    }

    #[must_use]
    pub fn may_publish(&self, term: Option<u64>) -> bool {
        orbist_trace::skip!(
            "Frequent check of the heartbeat's authority confirmation before releasing output"
        );
        let Some(term) = term else { return false };
        self.store
            .as_ref()
            .map_or(term == 0, |store| store.confirms_authority(term))
    }

    pub fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only store lookup");
        self.store
            .as_ref()
            .map_or(Ok(None), |store| store.lookup(scope, key))
    }

    pub fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        self.store
            .as_ref()
            .map_or_else(|| Ok(Vec::new()), |store| store.records(scope))
    }

    pub fn records_with_prefix(
        &self,
        scope: Scope,
        prefix: &str,
    ) -> Result<Vec<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only prefix scan");
        self.store.as_ref().map_or_else(
            || Ok(Vec::new()),
            |store| store.records_with_prefix(scope, prefix),
        )
    }

    pub fn export(&self, scopes: &[Scope]) -> Result<orbist_store::Export, ReplicaError> {
        orbist_trace::event!("coordinator.export", "scopes": scopes.len());
        match self.store.as_ref() {
            Some(store) => store.export(scopes),
            None => Ok(orbist_store::Export {
                schema: orbist_store::CURRENT_SCHEMA,
                records: Vec::new(),
            }),
        }
    }

    pub fn retain(
        &mut self,
        scope: Scope,
        older_than: u64,
        confirmation: orbist_store::Confirmation<'_>,
    ) -> Result<usize, ReplicaError> {
        orbist_trace::event!("coordinator.retain", "older_than": older_than);
        match self.store.as_mut() {
            Some(store) => store.retain(scope, older_than, confirmation),
            None => Ok(0),
        }
    }

    pub fn reset(
        &mut self,
        scopes: &[Scope],
        confirmation: orbist_store::Confirmation<'_>,
    ) -> Result<(), ReplicaError> {
        orbist_trace::event!("coordinator.reset", "scopes": scopes.len());
        match self.store.as_mut() {
            Some(store) => store.reset(scopes, confirmation),
            None => Ok(()),
        }
    }

    #[must_use]
    pub fn now(&self) -> Timestamp {
        self.clock
    }

    #[must_use]
    pub fn identity(&self) -> &PeerIdentity {
        &self.identity
    }

    pub fn confirms(&self, peer: &PeerIdentity) -> Result<(), Refusal> {
        if peer.tailnet_id != self.identity.tailnet_id {
            return Err(Refusal::ForeignTailnet);
        }
        let member = self
            .members
            .get(&peer.node_key)
            .ok_or(Refusal::NotEnrolled)?;
        if member.revoked {
            Err(Refusal::Revoked)
        } else {
            Ok(())
        }
    }

    #[must_use]
    pub fn capabilities(&self, node: &NodeKey) -> BTreeSet<String> {
        match self.members.get(node) {
            Some(member) if !member.revoked => member.capabilities.clone(),
            _ => BTreeSet::new(),
        }
    }

    pub fn withdraw_capability(&mut self, node: &NodeKey, capability: &str) -> Result<(), Refusal> {
        let mut member = self.members.get(node).ok_or(Refusal::NotEnrolled)?.clone();
        member.capabilities.remove(capability);
        let change = member.change(node, self.clock).map_err(unavailable)?;
        self.commit(&[change]).map_err(unavailable)?;
        self.members.insert(node.clone(), member);
        Ok(())
    }

    pub fn assignments(&self) -> impl Iterator<Item = (&AttemptRef, &Assignment)> {
        self.assignments.iter()
    }

    fn bind(
        &self,
        node: &NodeKey,
        attempt: AttemptRef,
    ) -> Result<Vec<(AttemptRef, Assignment)>, Refusal> {
        orbist_trace::skip!(
            "Binding computation; acknowledge and dispatch_order record the transitions"
        );
        self.generation()?;
        let member = self.members.get(node).ok_or(Refusal::NotEnrolled)?;
        if member.revoked {
            return Err(Refusal::Revoked);
        }
        if !member.role.runs_work() {
            return Err(Refusal::OutOfScope);
        }
        match self.assignments.get(&attempt) {
            Some(assignment) if assignment.node == *node => Ok(Vec::new()),
            Some(_) => Err(Refusal::AttemptAlreadyAssigned),
            None => Ok(vec![(
                attempt,
                Assignment {
                    execution: None,
                    node: node.clone(),
                    state: AttemptState::Pending,
                    progress: None,
                    offered: false,
                },
            )]),
        }
    }

    pub fn revoke(&mut self, node: &NodeKey) -> Result<(), Refusal> {
        let member = self.members.get_mut(node).ok_or(Refusal::NotEnrolled)?;
        member.revoked = true;
        let change = member.change(node, self.clock);
        self.commit(&[change.map_err(unavailable)?])
            .map_err(unavailable)
    }

    pub fn set_role(&mut self, node: &NodeKey, role: Role) -> Result<(), Refusal> {
        let mut member = self.members.get(node).ok_or(Refusal::NotEnrolled)?.clone();
        if member.revoked {
            return Err(Refusal::Revoked);
        }
        member.role = role;
        let change = member.change(node, self.clock).map_err(unavailable)?;
        self.commit(&[change]).map_err(unavailable)?;
        self.members.insert(node.clone(), member);
        Ok(())
    }

    pub fn set_progress(
        &mut self,
        attempt: &AttemptRef,
        progress: Progress,
    ) -> Result<(), Refusal> {
        let mut assignment = self
            .assignments
            .get(attempt)
            .ok_or(Refusal::OutOfScope)?
            .clone();
        assignment.progress = Some(progress);
        self.put_assignments(vec![(attempt.clone(), assignment)], &[])
    }

    #[must_use]
    pub fn status(&self, node: &NodeKey, now: Timestamp) -> Option<MemberStatus> {
        let member = self.members.get(node)?;
        let silent = Duration::from_millis(now.0.saturating_sub(member.last_seen.0));
        let liveness = if member.revoked {
            Liveness::Revoked
        } else if silent > HEARTBEAT_TIMEOUT {
            Liveness::Offline
        } else {
            Liveness::Online
        };
        Some(MemberStatus {
            role: member.role,
            liveness,
            last_seen: member.last_seen,
            free_slots: member.free_slots,
            running: member.running.clone(),
        })
    }

    pub fn member_nodes(&self) -> impl Iterator<Item = &NodeKey> {
        orbist_trace::skip!("Read-only iterator over enrolled member keys");
        self.members.keys()
    }

    #[must_use]
    pub fn member_name(&self, node: &NodeKey) -> Option<&str> {
        self.members.get(node).map(|member| member.name.as_str())
    }

    #[must_use]
    pub fn member_address(&self, node: &NodeKey) -> Option<&str> {
        orbist_trace::skip!("Read-only lookup of a member's saved address");
        self.members
            .get(node)
            .map(|member| member.address.as_str())
            .filter(|address| !address.is_empty())
    }

    pub fn report_discovered(&mut self, candidate: DiscoveredDevice) {
        orbist_trace::event!("fleet.candidate_discovered", "transport": candidate.transport.clone());
        if self.members.values().any(|member| {
            !member.revoked
                && ((!candidate.fingerprint.is_empty() && member.address == candidate.address)
                    || member.name == candidate.name)
        }) {
            return;
        }
        self.discovered.retain(|existing| {
            existing.id != candidate.id && existing.address != candidate.address
        });
        self.discovered.push(candidate);
    }

    #[must_use]
    pub fn discovered(&self) -> &[DiscoveredDevice] {
        orbist_trace::skip!("Read-only accessor for untrusted discovery candidates");
        &self.discovered
    }

    pub fn clear_discovered(&mut self) {
        orbist_trace::skip!("Clears cached untrusted discovery candidates before a fresh scan");
        self.discovered.clear();
    }

    #[must_use]
    pub fn offer_used_by(&self, offer_id: &[u8; 32]) -> Option<&NodeKey> {
        orbist_trace::skip!("Read-only lookup of whether an offer has been claimed");
        self.offers
            .get(offer_id)
            .and_then(|offer| offer.used_by.as_ref())
    }

    pub fn take_health_reports(&mut self) -> Vec<(NodeKey, HealthReport)> {
        orbist_trace::skip!("Drains pending worker health reports for ingestion by the service");
        std::mem::take(&mut self.pending_health)
    }

    #[must_use]
    pub fn member_route(&self, node: &NodeKey) -> Option<&str> {
        orbist_trace::skip!("Read-only lookup of a member's active route");
        self.members
            .get(node)
            .map(|member| member.route.as_str())
            .filter(|route| !route.is_empty())
    }

    pub fn set_member_route(&mut self, node: &NodeKey, route: &str) -> Result<(), Refusal> {
        let route = route.trim();
        if route.is_empty() {
            return Err(Refusal::OutOfScope);
        }
        let mut member = self
            .members
            .get(node)
            .filter(|member| !member.revoked)
            .ok_or(Refusal::OutOfScope)?
            .clone();
        if member.route == route {
            return Ok(());
        }
        route.clone_into(&mut member.route);
        let change = member.change(node, self.clock).map_err(unavailable)?;
        self.commit(&[change]).map_err(unavailable)?;
        self.members.insert(node.clone(), member);
        orbist_trace::event!("fleet.member_route_changed", "route": route);
        Ok(())
    }

    pub fn rename_member(&mut self, node: &NodeKey, name: &str) -> Result<(), Refusal> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Refusal::OutOfScope);
        }
        let mut member = self
            .members
            .get(node)
            .filter(|member| !member.revoked)
            .ok_or(Refusal::OutOfScope)?
            .clone();
        name.clone_into(&mut member.name);
        let change = member.change(node, self.clock).map_err(unavailable)?;
        self.commit(&[change]).map_err(unavailable)?;
        self.members.insert(node.clone(), member);
        orbist_trace::event!("fleet.member_renamed");
        Ok(())
    }

    pub fn set_member_address(&mut self, node: &NodeKey, address: &str) -> Result<(), Refusal> {
        let address = address.trim();
        if address.is_empty() {
            return Err(Refusal::OutOfScope);
        }
        let mut member = self
            .members
            .get(node)
            .filter(|member| !member.revoked)
            .ok_or(Refusal::OutOfScope)?
            .clone();
        address.clone_into(&mut member.address);
        let change = member.change(node, self.clock).map_err(unavailable)?;
        self.commit(&[change]).map_err(unavailable)?;
        self.members.insert(node.clone(), member);
        orbist_trace::event!("fleet.member_address_changed");
        Ok(())
    }

    pub(crate) fn workers(&self) -> Vec<(NodeKey, String)> {
        self.members
            .iter()
            .filter(|(_, member)| member.role == Role::Worker && !member.revoked)
            .map(|(node, member)| (node.clone(), member.name.clone()))
            .collect()
    }

    #[must_use]
    pub fn assignment(&self, attempt: &AttemptRef) -> Option<&Assignment> {
        self.assignments.get(attempt)
    }

    fn enroll(
        &mut self,
        session: &mut Session,
        accept: &PairingAccept,
        now: Timestamp,
    ) -> Result<Message, WireRefusal> {
        orbist_trace::event!("coordinator.enroll_attempt", "role": accept.role);
        let node = session.peer.node_key.clone();
        let offer = self
            .offers
            .get(&accept.offer_id)
            .filter(|offer| {
                bool::from(
                    offer
                        .secret_digest
                        .ct_eq(&persisted::digest(&accept.secret)),
                )
            })
            .ok_or(Refusal::UnknownCredential)?;
        let member = self.members.get(&node).filter(|member| !member.revoked);
        let retry = offer.used_by.as_ref() == Some(&node)
            && member.is_some_and(|member| member.device_key == accept.proof.device_key);
        if offer.used_by.is_some() && !retry {
            return Err(Refusal::CredentialReused.into());
        }
        if !retry && now >= offer.expires_at {
            return Err(Refusal::CredentialExpired.into());
        }
        if offer.device_name != session.peer.device_name
            || offer.role != accept.role
            || offer.pin.as_ref().is_some_and(|pin| pin != &node)
        {
            return Err(Refusal::OutOfScope.into());
        }
        if !retry && member.is_some() {
            return Err(Refusal::DuplicateEnrollment.into());
        }
        let route = accept
            .advertisement
            .route
            .clone()
            .filter(|route| !route.trim().is_empty())
            .unwrap_or_else(|| infer_route(accept.advertisement.address));
        let advertisement =
            Self::verify(session, accept.role, &accept.advertisement, &accept.proof)?;
        if let Some(member) = member.filter(|_| retry) {
            let role = member.role;
            self.admit(session, &advertisement);
            return self.welcome(advertisement, role).map_err(WireRefusal::from);
        }
        let mut offer = offer.clone();
        offer.used_by = Some(node.clone());
        let member = Member {
            device_key: accept.proof.device_key,
            role: accept.role,
            revoked: false,
            last_seen: now,
            free_slots: 0,
            running: Vec::new(),
            capabilities: advertisement.capabilities.clone(),
            name: session.peer.device_name.clone(),
            address: accept
                .advertisement
                .address
                .map_or_default(|address| address.to_string()),
            route,
        };
        let changes = vec![
            offer.change(now).map_err(unavailable)?,
            member.change(&node, now).map_err(unavailable)?,
        ];
        self.commit(&changes).map_err(unavailable)?;
        self.offers.insert(accept.offer_id, offer);
        self.discovered.retain(|candidate| {
            candidate.name != member.name && candidate.address != member.address
        });
        self.members.insert(node, member);
        orbist_trace::event!("fleet.enrolled", "role": accept.role);
        self.admit(session, &advertisement);
        self.welcome(advertisement, accept.role)
            .map_err(WireRefusal::from)
    }

    fn authenticate(
        &mut self,
        session: &mut Session,
        role: Role,
        advertisement: &Advertisement,
        proof: &IdentityProof,
        now: Timestamp,
    ) -> Result<Message, WireRefusal> {
        orbist_trace::event!("coordinator.authenticate_attempt", "role": role);
        let member = self
            .members
            .get_mut(&session.peer.node_key)
            .ok_or(Refusal::NotEnrolled)?;
        if member.revoked {
            return Err(Refusal::Revoked.into());
        }
        if member.device_key != proof.device_key {
            return Err(Refusal::InvalidProof.into());
        }
        let assigned = member.role;
        let address = advertisement.address;
        let advertised_route = advertisement.route.clone();
        let advertisement = Self::verify(session, role, advertisement, proof)?;
        assigned
            .access()
            .admit(advertisement.version.major)
            .map_err(|error| skew_refusal(error, assigned))?;
        if Duration::from_millis(now.0.saturating_sub(member.last_seen.0)) > HEARTBEAT_TIMEOUT {
            orbist_trace::event!("fleet.reconnected", "role": assigned);
        }
        member.last_seen = now;
        let mut changed = member.capabilities != advertisement.capabilities;
        if member.address.is_empty()
            && let Some(address) = address
        {
            member.address = address.to_string();
            changed = true;
        }
        if let Some(route) = advertised_route.filter(|route| !route.trim().is_empty()) {
            if member.route != route {
                member.route = route;
                changed = true;
            }
        } else if member.route.is_empty() {
            let inferred = infer_route(address);
            if !inferred.is_empty() {
                member.route = inferred;
                changed = true;
            }
        }
        member.capabilities.clone_from(&advertisement.capabilities);
        let change = changed.then(|| member.change(&session.peer.node_key, now));
        if let Some(change) = change {
            self.commit(&[change.map_err(unavailable)?])
                .map_err(unavailable)?;
        }
        self.admit(session, &advertisement);
        self.welcome(advertisement, assigned)
            .map_err(WireRefusal::from)
    }

    fn verify(
        session: &Session,
        role: Role,
        remote: &Advertisement,
        proof: &IdentityProof,
    ) -> Result<Advertisement, WireRefusal> {
        orbist_trace::skip!("Authentication proofs stay out of device traces");
        let transcript = Transcript {
            nonce: &session.nonce,
            identity: &session.peer,
            role,
        };
        if !proof.verifies(&transcript) {
            return Err(Refusal::InvalidProof.into());
        }
        let local = Advertisement {
            route: remote.route.clone(),
            ..Advertisement::new(ProtocolVersion::CURRENT, CAPABILITIES)
        };
        let negotiated =
            negotiate(&local, remote, role).map_err(|error| skew_refusal(error, role))?;
        Ok(Advertisement {
            address: None,
            route: remote.route.clone(),
            version: negotiated.version,
            capabilities: negotiated.capabilities,
        })
    }

    fn admit(&self, session: &mut Session, advertisement: &Advertisement) {
        orbist_trace::event!("coordinator.session_admitted", "node": session.peer.node_key.0.clone());
        session.authenticated = true;
        session.capabilities.clone_from(&advertisement.capabilities);
        session.reconcile = self
            .unfinished(&session.peer.node_key)
            .filter(|(_, assignment)| assignment.execution.is_none())
            .map(|(attempt, _)| attempt.clone())
            .collect();
    }

    fn unfinished<'a>(
        &'a self,
        node: &'a NodeKey,
    ) -> impl Iterator<Item = (&'a AttemptRef, &'a Assignment)> {
        self.assignments
            .iter()
            .filter(move |(_, assignment)| assignment.node == *node && !assignment.state.is_final())
    }

    fn check_session(&self, session: &Session) -> Result<(), Refusal> {
        let member = self
            .members
            .get(&session.peer.node_key)
            .filter(|_| session.authenticated)
            .ok_or(Refusal::Unauthenticated)?;
        if member.revoked {
            Err(Refusal::Revoked)
        } else {
            Ok(())
        }
    }

    fn heartbeat(
        &mut self,
        session: &mut Session,
        heartbeat: Heartbeat,
        now: Timestamp,
    ) -> Result<(), Refusal> {
        self.check_session(session)?;
        let node = &session.peer.node_key;
        let stopped: Vec<AttemptRef> = self
            .unfinished(node)
            .filter(|(attempt, assignment)| {
                assignment.execution.is_none()
                    && assignment.state == AttemptState::Running
                    && !heartbeat.running.contains(attempt)
            })
            .map(|(attempt, _)| attempt.clone())
            .collect();
        session.reconcile.extend(stopped);
        if let Some(member) = self.members.get_mut(node) {
            member.last_seen = now;
            if member.free_slots != heartbeat.free_slots
                || member.running.len() != heartbeat.running.len()
            {
                orbist_trace::event!("worker.load", "free_slots": heartbeat.free_slots, "running": heartbeat.running.len());
            }
            member.free_slots = heartbeat.free_slots;
            member.running = heartbeat.running;
        }
        if let Some(health) = heartbeat.health {
            self.pending_health.push((node.clone(), health));
        }
        Ok(())
    }

    fn acknowledge(
        &mut self,
        node: &NodeKey,
        attempt: &AttemptRef,
        accepted: bool,
    ) -> Result<(), Refusal> {
        orbist_trace::event!("coordinator.attempt_acknowledged", "node": node.0.clone(), "accepted": accepted);
        if self
            .assignments
            .get(attempt)
            .is_some_and(|assignment| assignment.execution.is_some())
        {
            return Err(Refusal::OutOfScope);
        }
        let state = if accepted {
            AttemptState::Running
        } else {
            AttemptState::Failed {
                reason: "declined by device".to_owned(),
            }
        };
        let changed = self
            .updated(node, attempt, state)
            .map(|assignment| (attempt.clone(), assignment));
        self.put_assignments(changed.into_iter().collect(), &[])
    }

    fn reconcile(&mut self, node: &NodeKey, reports: Vec<AttemptReport>) -> Result<(), Refusal> {
        orbist_trace::event!("coordinator.reconciled", "node": node.0.clone(), "reports": reports.len());
        if reports.iter().any(|report| {
            self.assignments
                .get(&report.attempt)
                .is_some_and(|assignment| assignment.execution.is_some())
        }) {
            return Err(Refusal::OutOfScope);
        }
        let changed = reports
            .into_iter()
            .filter_map(|report| {
                let state = report.state.unwrap_or(AttemptState::Pending);
                self.updated(node, &report.attempt, state)
                    .map(|assignment| (report.attempt, assignment))
            })
            .collect();
        self.put_assignments(changed, &[])
    }

    fn updated(
        &self,
        node: &NodeKey,
        attempt: &AttemptRef,
        state: AttemptState,
    ) -> Option<Assignment> {
        orbist_trace::skip!("Pure assignment update computation");
        let current = self.assignments.get(attempt).filter(|assignment| {
            assignment.execution.is_none()
                && assignment.node == *node
                && !assignment.state.is_final()
                && assignment.state != state
        })?;
        Some(Assignment {
            state,
            ..current.clone()
        })
    }

    fn put_assignments(
        &mut self,
        changed: Vec<(AttemptRef, Assignment)>,
        records: &[Change],
    ) -> Result<(), Refusal> {
        let mut batch = changed
            .iter()
            .map(|(attempt, assignment)| persisted::binding(attempt, assignment, self.clock))
            .collect::<Result<Vec<_>, _>>()
            .map_err(unavailable)?;
        batch.extend_from_slice(records);
        self.commit(&batch).map_err(unavailable)?;
        self.assignments.extend(changed);
        Ok(())
    }

    fn commit(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        match &mut self.store {
            Some(store) if !changes.is_empty() => store.record(changes),
            _ => Ok(()),
        }
    }

    fn mark_offered(&mut self, attempt: &AttemptRef) -> Result<(), Refusal> {
        match self.assignments.get(attempt) {
            Some(held) if !held.offered => {
                let marked = Assignment {
                    offered: true,
                    ..held.clone()
                };
                self.put_assignments(vec![(attempt.clone(), marked)], &[])
            }
            _ => Ok(()),
        }
    }

    fn progress(
        &self,
        session: &Session,
        attempt: AttemptRef,
        steps: bool,
    ) -> Result<Message, Refusal> {
        if steps && !session.capabilities.contains(PROGRESS_STEPS) {
            return Err(Refusal::OutOfScope);
        }
        let progress = self
            .assignments
            .get(&attempt)
            .and_then(|assignment| assignment.progress.clone())
            .map(|progress| Progress {
                steps: progress.steps.filter(|_| steps),
                ..progress
            });
        Ok(Message::ProgressReport { attempt, progress })
    }

    fn withdrawn_from(&self, session: &Session) -> Option<AttemptRef> {
        if !session.capabilities.contains(ATTEMPT_WITHDRAWAL) {
            return None;
        }
        let member = self.members.get(&session.peer.node_key)?;
        member
            .running
            .iter()
            .find(|attempt| {
                !session.offered.contains(attempt)
                    && self.assignments.get(attempt).is_some_and(|held| {
                        held.node == session.peer.node_key
                            && matches!(&held.state, AttemptState::Failed { reason } if reason == MOVED)
                    })
            })
            .cloned()
    }

    fn next_for(&mut self, session: &mut Session) -> Message {
        orbist_trace::skip!("Frequent poll step that selects the next outgoing message");
        if !session.reconcile.is_empty() {
            return Message::ReconcileRequest {
                attempts: std::mem::take(&mut session.reconcile).into_iter().collect(),
            };
        }
        if let Some(attempt) = self.withdrawn_from(session) {
            session.offered.insert(attempt.clone());
            return Message::AssignmentWithdrawn { attempt };
        }
        let node = &session.peer.node_key;
        if let Ok(config) = self.device_settings(node)
            && config.pending()
            && !config.failed
            && session
                .capabilities
                .contains(orbist_protocol::control::SETTINGS)
        {
            return Message::Control(orbist_protocol::ControlOrder {
                id: orbist_protocol::control::CONFIG_BIT | config.desired,
                action: orbist_protocol::DeviceControl::Configure {
                    values: config.values,
                },
            });
        }
        let matched = !self.awaits_update(node);
        let pending = self
            .unfinished(&session.peer.node_key)
            .filter(|_| matched)
            .find(|(attempt, assignment)| {
                assignment.execution.is_none()
                    && assignment.state == AttemptState::Pending
                    && !session.offered.contains(attempt)
            })
            .map(|(attempt, _)| attempt.clone());
        match pending {
            Some(attempt) if self.mark_offered(&attempt).is_ok() => {
                session.offered.insert(attempt.clone());
                Message::AssignmentOffer { attempt }
            }
            _ if session.capabilities.contains(DEVICE_CONTROL) => self
                .send_control(&session.peer.node_key)
                .map_or(Message::Idle, Message::Control),
            _ => Message::Idle,
        }
    }
}

fn unavailable<E>(_: E) -> Refusal {
    Refusal::StorageUnavailable
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WireRefusal {
    pub reason: Refusal,
    pub detail: Option<String>,
}

impl From<Refusal> for WireRefusal {
    fn from(reason: Refusal) -> Self {
        orbist_trace::skip!("Wraps a protocol refusal without extra detail");
        Self {
            reason,
            detail: None,
        }
    }
}

fn skew_refusal(error: ProtocolError, role: Role) -> WireRefusal {
    orbist_trace::skip!("Pure conversion of version skew error into a detailed refusal");
    let detail = match error {
        ProtocolError::MajorOutOfWindow {
            offered,
            floor,
            ceiling,
        } => Some(version_skew_detail(offered, floor, ceiling, Some(role))),
        _ => None,
    };
    WireRefusal {
        reason: Refusal::MajorOutOfWindow,
        detail,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CoordinatorError {
    #[error("refused: {0}")]
    Refused(Refusal),
    #[error(transparent)]
    Failed(ProtocolError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Durability(#[from] ReplicaError),
}
