use std::{
    collections::{BTreeMap, BTreeSet},
    net::SocketAddr,
    time::Duration,
};

use orbist_domain::tasks::AttemptRef;
use orbist_protocol::{
    Advertisement, AttemptReport, AttemptState, Heartbeat, HomePin, IdentityProof, Message,
    NodeKey, PairingAccept, PairingOffer, PeerIdentity, ProtocolError, ProtocolVersion, Refusal,
    Role, Timestamp, Transcript, negotiate, nonce,
};
use subtle::ConstantTimeEq;

use crate::CAPABILITIES;

const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(15);

struct OfferRecord {
    secret: [u8; 32],
    device_name: String,
    role: Role,
    expires_at: Timestamp,
    used_by: Option<NodeKey>,
}

struct Member {
    device_key: [u8; 32],
    role: Role,
    revoked: bool,
    last_seen: Timestamp,
    free_slots: u32,
    running: Vec<AttemptRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub node: NodeKey,
    pub state: AttemptState,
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
}

impl Coordinator {
    #[must_use]
    pub fn new(identity: PeerIdentity, address: SocketAddr) -> Self {
        Self {
            identity,
            address,
            offers: BTreeMap::new(),
            members: BTreeMap::new(),
            assignments: BTreeMap::new(),
        }
    }

    pub fn issue_offer(
        &mut self,
        device_name: &str,
        role: Role,
        expires_at: Timestamp,
    ) -> Result<PairingOffer, ProtocolError> {
        let offer = PairingOffer {
            offer_id: nonce()?,
            secret: nonce()?,
            device_name: device_name.to_owned(),
            role,
            expires_at,
            home: HomePin {
                identity: self.identity.clone(),
                address: self.address,
            },
        };
        self.offers.insert(
            offer.offer_id,
            OfferRecord {
                secret: offer.secret,
                device_name: offer.device_name.clone(),
                role,
                expires_at,
                used_by: None,
            },
        );
        Ok(offer)
    }

    pub fn open(&self, peer: PeerIdentity) -> Result<Session, SessionRejection> {
        if peer.tailnet_id != self.identity.tailnet_id {
            return Err(SessionRejection::Refused(Refusal::ForeignTailnet));
        }
        Ok(Session {
            peer,
            nonce: nonce().map_err(SessionRejection::Failed)?,
            authenticated: false,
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
                self.acknowledge(&session.peer.node_key, &attempt, accepted);
                Ok(self.next_for(session))
            }
            Message::ReconcileResponse { reports } => {
                self.check_session(session)?;
                self.reconcile(&session.peer.node_key, reports);
                Ok(self.next_for(session))
            }
            Message::Challenge { .. }
            | Message::Welcome { .. }
            | Message::Refused { .. }
            | Message::AssignmentOffer { .. }
            | Message::ReconcileRequest { .. }
            | Message::Idle => Err(Refusal::Unauthenticated),
        }
    }

    pub fn assign(&mut self, node: &NodeKey, attempt: AttemptRef) -> Result<(), Refusal> {
        let member = self.members.get(node).ok_or(Refusal::NotEnrolled)?;
        if member.revoked {
            return Err(Refusal::Revoked);
        }
        if !member.role.runs_work() {
            return Err(Refusal::OutOfScope);
        }
        let assignment = self.assignments.entry(attempt).or_insert(Assignment {
            node: node.clone(),
            state: AttemptState::Pending,
        });
        if assignment.node == *node {
            Ok(())
        } else {
            Err(Refusal::AttemptAlreadyAssigned)
        }
    }

    pub fn revoke(&mut self, node: &NodeKey) {
        if let Some(member) = self.members.get_mut(node) {
            member.revoked = true;
        }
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

    #[must_use]
    pub fn assignment(&self, attempt: &AttemptRef) -> Option<&Assignment> {
        self.assignments.get(attempt)
    }

    fn enroll(
        &mut self,
        session: &mut Session,
        accept: &PairingAccept,
        now: Timestamp,
    ) -> Result<Message, Refusal> {
        let node = session.peer.node_key.clone();
        let offer = self
            .offers
            .get(&accept.offer_id)
            .filter(|offer| bool::from(offer.secret.ct_eq(&accept.secret)))
            .ok_or(Refusal::UnknownCredential)?;
        let member = self.members.get(&node).filter(|member| !member.revoked);
        let retry = offer.used_by.as_ref() == Some(&node)
            && member.is_some_and(|member| member.device_key == accept.proof.device_key);
        if offer.used_by.is_some() && !retry {
            return Err(Refusal::CredentialReused);
        }
        if !retry && now >= offer.expires_at {
            return Err(Refusal::CredentialExpired);
        }
        if offer.device_name != session.peer.device_name || offer.role != accept.role {
            return Err(Refusal::OutOfScope);
        }
        if !retry && member.is_some() {
            return Err(Refusal::DuplicateEnrollment);
        }
        let advertisement =
            Self::verify(session, accept.role, &accept.advertisement, &accept.proof)?;
        if let Some(offer) = self.offers.get_mut(&accept.offer_id) {
            offer.used_by = Some(node.clone());
        }
        self.members.insert(
            node,
            Member {
                device_key: accept.proof.device_key,
                role: accept.role,
                revoked: false,
                last_seen: now,
                free_slots: 0,
                running: Vec::new(),
            },
        );
        self.admit(session);
        Ok(Message::Welcome { advertisement })
    }

    fn authenticate(
        &mut self,
        session: &mut Session,
        role: Role,
        advertisement: &Advertisement,
        proof: &IdentityProof,
        now: Timestamp,
    ) -> Result<Message, Refusal> {
        let member = self
            .members
            .get_mut(&session.peer.node_key)
            .ok_or(Refusal::NotEnrolled)?;
        if member.revoked {
            return Err(Refusal::Revoked);
        }
        if member.role != role {
            return Err(Refusal::OutOfScope);
        }
        if member.device_key != proof.device_key {
            return Err(Refusal::InvalidProof);
        }
        let advertisement = Self::verify(session, role, advertisement, proof)?;
        member.last_seen = now;
        self.admit(session);
        Ok(Message::Welcome { advertisement })
    }

    fn verify(
        session: &Session,
        role: Role,
        remote: &Advertisement,
        proof: &IdentityProof,
    ) -> Result<Advertisement, Refusal> {
        let transcript = Transcript {
            nonce: &session.nonce,
            identity: &session.peer,
            role,
        };
        if !proof.verifies(&transcript) {
            return Err(Refusal::InvalidProof);
        }
        let local = Advertisement::new(ProtocolVersion::CURRENT, CAPABILITIES);
        let negotiated = negotiate(&local, remote, role).map_err(|_| Refusal::MajorOutOfWindow)?;
        Ok(Advertisement {
            version: negotiated.version,
            capabilities: negotiated.capabilities,
        })
    }

    fn admit(&self, session: &mut Session) {
        session.authenticated = true;
        session.reconcile = self
            .unfinished(&session.peer.node_key)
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
                assignment.state == AttemptState::Running && !heartbeat.running.contains(attempt)
            })
            .map(|(attempt, _)| attempt.clone())
            .collect();
        session.reconcile.extend(stopped);
        if let Some(member) = self.members.get_mut(node) {
            member.last_seen = now;
            member.free_slots = heartbeat.free_slots;
            member.running = heartbeat.running;
        }
        Ok(())
    }

    fn acknowledge(&mut self, node: &NodeKey, attempt: &AttemptRef, accepted: bool) {
        if let Some(assignment) = self.assignments.get_mut(attempt)
            && assignment.node == *node
            && !assignment.state.is_final()
        {
            assignment.state = if accepted {
                AttemptState::Running
            } else {
                AttemptState::Failed {
                    reason: "declined by device".to_owned(),
                }
            };
        }
    }

    fn reconcile(&mut self, node: &NodeKey, reports: Vec<AttemptReport>) {
        for report in reports {
            if let Some(assignment) = self.assignments.get_mut(&report.attempt)
                && assignment.node == *node
                && !assignment.state.is_final()
            {
                assignment.state = report.state.unwrap_or(AttemptState::Pending);
            }
        }
    }

    fn next_for(&self, session: &mut Session) -> Message {
        if !session.reconcile.is_empty() {
            return Message::ReconcileRequest {
                attempts: std::mem::take(&mut session.reconcile).into_iter().collect(),
            };
        }
        let pending = self
            .unfinished(&session.peer.node_key)
            .find(|(attempt, assignment)| {
                assignment.state == AttemptState::Pending && !session.offered.contains(attempt)
            })
            .map(|(attempt, _)| attempt.clone());
        match pending {
            Some(attempt) => {
                session.offered.insert(attempt.clone());
                Message::AssignmentOffer { attempt }
            }
            None => Message::Idle,
        }
    }
}

#[derive(Debug)]
pub enum SessionRejection {
    Refused(Refusal),
    Failed(ProtocolError),
}
