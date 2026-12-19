use orbist_protocol::workload::{BUSY_CHECKOUT, Batch, EXECUTION, Poll};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use orbist_domain::tasks::AttemptRef;
use orbist_net::{Connection, NetError, Transport};
use orbist_protocol::{
    Advertisement, AttemptReport, AttemptState, ControlOrder, DeviceKey, DriverReport, Envelope,
    HealthReport, Heartbeat, HomePin, Message, NodeKey, PairingAccept, PairingOffer, Progress,
    ProtocolVersion, Refusal, Role, Transcript,
};

use orbist_remote::control::{BrainPermit, permit_of};
use orbist_remote::launch::{Decision, Worker};
use orbist_store::{Scope, Store};
use serde::{Deserialize, Serialize};

use crate::{
    CAPABILITIES, DRIVER_DISCOVERY, PROGRESS_STEPS, ReplicaError, SessionError,
    consensus::admits_generation, durable::put,
};

mod admission;

const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Serialize, Deserialize)]
enum LedgerEntry {
    Attempt {
        attempt: AttemptRef,
        state: AttemptState,
        #[serde(default)]
        launch: Option<Launch>,
    },
    Drain(bool),
    Homes {
        generation: u64,
        standbys: Vec<HomePin>,
        #[serde(default)]
        worker: Option<Worker>,
    },
}

#[derive(Clone, Serialize, Deserialize)]
struct Launch {
    decision: Decision,
    withdrawn: bool,
}

pub struct Device {
    worker: Option<Worker>,
    session: Option<NodeKey>,
    launches: BTreeMap<AttemptRef, Launch>,
    draining: bool,
    key: DeviceKey,
    role: Role,
    version: ProtocolVersion,
    home: Option<HomePin>,
    standbys: Vec<HomePin>,
    generation: u64,
    ledger: Option<Store>,
    credential: Option<([u8; 32], [u8; 32])>,
    attempts: BTreeMap<AttemptRef, AttemptState>,
    executions: u32,
    capacity: Option<u32>,
    sequence: u64,
    watched: Option<AttemptRef>,
    control: Option<ControlOrder>,
    control_report: Option<(u64, Option<String>, Option<String>)>,
    progress: Option<Progress>,
    drivers: Vec<DriverReport>,
    drivers_known_by: Option<HomePin>,
    health: Option<HealthReport>,
    route: Option<String>,
}

pub(crate) fn wall_ms() -> Result<u64, SessionError> {
    orbist_trace::skip!("Pure wall clock reading");
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .ok_or(SessionError::Refused {
            reason: Refusal::Revoked,
            detail: None,
        })
}

impl Device {
    #[must_use]
    pub fn new(key: DeviceKey, role: Role) -> Self {
        orbist_trace::skip!("Pure device constructor");
        Self {
            key,
            role,
            version: ProtocolVersion::CURRENT,
            home: None,
            standbys: Vec::new(),
            generation: 0,
            ledger: None,
            credential: None,
            drivers: Vec::new(),
            drivers_known_by: None,
            attempts: BTreeMap::new(),
            executions: 0,
            capacity: None,
            worker: None,
            session: None,
            launches: BTreeMap::new(),
            draining: false,
            sequence: 0,
            watched: None,
            control: None,
            control_report: None,
            progress: None,
            health: None,
            route: None,
        }
    }

    pub fn persistent(key: DeviceKey, role: Role, ledger: Store) -> Result<Self, ReplicaError> {
        orbist_trace::event!("device.ledger_loaded");
        let mut device = Self::new(key, role);
        for record in ledger.records(Scope::Ledger)? {
            match serde_json::from_value(record.value)? {
                LedgerEntry::Drain(draining) => device.draining = draining,
                LedgerEntry::Attempt {
                    attempt,
                    state,
                    launch,
                } => {
                    if let Some(launch) = launch {
                        device.launches.insert(attempt.clone(), launch);
                    }
                    device.attempts.insert(attempt, state);
                }
                LedgerEntry::Homes {
                    generation,
                    standbys,
                    worker,
                } => {
                    device.worker = worker;
                    device.generation = generation;
                    device.standbys = standbys;
                }
            }
        }
        device.capacity = Some(1);
        device.ledger = Some(ledger);
        Ok(device)
    }

    #[must_use]
    pub fn role(&self) -> Role {
        self.role
    }

    pub fn accept_offer(&mut self, offer: PairingOffer) {
        orbist_trace::event!("device.offer_accepted");
        self.session = None;
        self.credential = Some((offer.offer_id, offer.secret));
        self.home = Some(offer.home);
    }

    pub fn forget_offer(&mut self) {
        self.credential = None;
    }

    pub fn set_version(&mut self, version: ProtocolVersion) {
        self.version = version;
    }

    pub fn set_free_slots(&mut self, free_slots: u32) {
        orbist_trace::event!("device.slots_set", "free_slots": free_slots);
        self.capacity = Some(free_slots);
    }

    pub fn watch(&mut self, attempt: AttemptRef) {
        self.watched = Some(attempt);
    }

    #[must_use]
    pub fn progress(&self) -> Option<&Progress> {
        self.progress.as_ref()
    }

    #[must_use]
    pub fn attempt(&self, attempt: &AttemptRef) -> Option<&AttemptState> {
        self.attempts.get(attempt)
    }

    #[must_use]
    pub fn executions(&self) -> u32 {
        self.executions
    }

    #[must_use]
    pub fn complete(&mut self, attempt: &AttemptRef, output: &str) -> Option<()> {
        orbist_trace::event!("device.attempt_completed", "task": attempt.task_id.0, "attempt": attempt.attempt_id.0);
        if self.launches.contains_key(attempt) {
            return None;
        }
        if self.attempts.get(attempt)?.is_final() {
            return Some(());
        }
        let state = AttemptState::Completed {
            output: output.to_owned(),
        };
        self.note_attempt(attempt, state, None).ok()
    }

    fn note_attempt(
        &mut self,
        attempt: &AttemptRef,
        state: AttemptState,
        launch: Option<Launch>,
    ) -> Result<(), ReplicaError> {
        orbist_trace::event!("device.attempt_noted", "task": attempt.task_id.0, "attempt": attempt.attempt_id.0);
        let entry = LedgerEntry::Attempt {
            attempt: attempt.clone(),
            state: state.clone(),
            launch: launch.clone(),
        };
        self.note(&serde_json::to_string(attempt)?, &entry)?;
        if let Some(launch) = launch {
            self.launches.insert(attempt.clone(), launch);
        }
        self.attempts.insert(attempt.clone(), state);
        Ok(())
    }

    fn note(&self, key: &str, entry: &LedgerEntry) -> Result<(), ReplicaError> {
        if let Some(ledger) = &self.ledger {
            ledger.apply(&[put(Scope::Ledger, key, entry, 0)?])?;
        }
        if let LedgerEntry::Attempt { attempt, state, .. } = entry {
            orbist_trace::event!("worker.attempt", "task": attempt.task_id.0,
            "attempt": attempt.attempt_id.0, "state": match state {
                AttemptState::Pending => "pending",
                AttemptState::Running => "running",
                AttemptState::Completed { .. } => "completed",
                AttemptState::Failed { .. } => "failed",
            });
        }
        Ok(())
    }

    pub async fn sync<T: Transport>(&mut self, transport: &T) -> Result<(), SessionError> {
        orbist_trace::skip!("Delegates to sync_work, which exchanges the poll");
        self.sync_work(transport, None).await.map(drop)
    }

    pub async fn sync_work<T: Transport>(
        &mut self,
        transport: &T,
        poll: Option<&Poll>,
    ) -> Result<Option<Batch>, SessionError> {
        let sent = Instant::now();
        let wall = wall_ms()?;
        let permit = permit_of(
            poll.map(|p| p.generation)
                .filter(|generation| *generation == self.generation),
            crate::coordinator::HEARTBEAT_TIMEOUT.as_secs() * 1000,
            0,
            sent,
            wall,
        );
        self.session = None;
        let home = self.home.clone().ok_or(SessionError::NotPaired)?;
        let mut failure = match self
            .sync_with(transport, &home, poll, permit.as_ref())
            .await
        {
            Ok(reply) => return Ok(reply),
            Err(error) => error,
        };
        for standby in self.standbys.clone() {
            if standby == home || !failure.allows_another_home() {
                continue;
            }
            match self
                .sync_with(transport, &standby, poll, permit.as_ref())
                .await
            {
                Ok(reply) => {
                    self.standbys.retain(|pin| *pin != standby);
                    orbist_trace::event!("worker.failover", "generation": self.generation);
                    self.standbys.push(home);
                    self.home = Some(standby);
                    self.remember_homes()?;
                    return Ok(reply);
                }
                Err(error) => failure = error,
            }
        }
        self.session = None;
        Err(failure)
    }

    fn remember_homes(&self) -> Result<(), ReplicaError> {
        orbist_trace::skip!(
            "Persistence helper for the stored home list; set callers record the change"
        );
        let entry = LedgerEntry::Homes {
            generation: self.generation,
            standbys: self.standbys.clone(),
            worker: self.worker.clone(),
        };
        self.note("homes", &entry)
    }

    async fn sync_with<T: Transport>(
        &mut self,
        transport: &T,
        home: &HomePin,
        poll: Option<&Poll>,
        permit: Option<&BrainPermit>,
    ) -> Result<Option<Batch>, SessionError> {
        orbist_trace::skip!(
            "Frequent home poll exchange; message payloads and proofs are not traced"
        );
        let mut connection = transport.connect(home.address, &home.identity).await?;
        let nonce = match self.receive(&mut connection).await? {
            Message::Challenge { nonce } => nonce,
            other => return Err(SessionError::from_reply(other)),
        };
        let greeting = self.greeting(transport, &nonce, poll)?;
        self.send(&mut connection, greeting).await?;
        let (steps, discovery, execution, busy) = self.accept_welcome(
            self.receive(&mut connection).await?,
            &home.identity.node_key,
            &transport.local_identity().node_key,
        )?;
        let heartbeat = self.heartbeat();
        self.send(&mut connection, heartbeat).await?;
        let mut reported = self.control_report.take();
        let mut found = (discovery && self.drivers_known_by.as_ref() != Some(home))
            .then(|| self.drivers.clone())
            .filter(|drivers| !drivers.is_empty());
        loop {
            let reply = match self.receive(&mut connection).await? {
                Message::Idle => match reported.take() {
                    Some((id, failure, outcome)) => Message::ControlReport {
                        id,
                        failure,
                        outcome,
                    },
                    None => match found.take() {
                        Some(drivers) => {
                            self.drivers_known_by = Some(home.clone());
                            Message::DriversFound { drivers }
                        }
                        None => break,
                    },
                },
                Message::AssignmentOffer { attempt } => self.start(
                    attempt,
                    &home.identity.node_key,
                    &transport.local_identity().node_key,
                )?,
                Message::AssignmentWithdrawn { attempt } => self.withdraw(attempt)?,
                Message::ReconcileRequest { attempts } => self.report(attempts),
                Message::Control(order) => {
                    if matches!(
                        order.action,
                        orbist_protocol::DeviceControl::Configure { .. }
                    ) && let Some((id, failure, outcome)) = reported.take()
                    {
                        self.send(
                            &mut connection,
                            Message::ControlReport {
                                id,
                                failure,
                                outcome,
                            },
                        )
                        .await?;
                        continue;
                    }
                    self.control = Some(order);
                    break;
                }
                other => return Err(SessionError::from_reply(other)),
            };
            self.send(&mut connection, reply).await?;
        }
        if let Some(attempt) = self.watched.clone() {
            let request = Message::ProgressRequest { attempt, steps };
            self.send(&mut connection, request).await?;
            match self.receive(&mut connection).await? {
                Message::ProgressReport { progress, .. } => self.progress = progress,
                other => return Err(SessionError::from_reply(other)),
            }
        }
        self.session = Some(home.identity.node_key.clone());
        if let Some(poll) =
            poll.filter(|_| execution && self.role.runs_work() && self.control.is_none())
        {
            return self
                .exchange_work_poll(
                    &mut connection,
                    transport.local_identity(),
                    poll,
                    (permit, busy),
                )
                .await;
        }
        Ok(None)
    }

    fn accept_welcome(
        &mut self,
        reply: Message,
        home: &NodeKey,
        local: &NodeKey,
    ) -> Result<(bool, bool, bool, bool), SessionError> {
        orbist_trace::skip!("Applies coordinator welcome state and extracts peer capability flags");
        let Message::Welcome {
            advertisement,
            role,
            generation,
            standbys,
        } = reply
        else {
            return Err(SessionError::from_reply(reply));
        };
        if !admits_generation(self.generation, generation) {
            return Err(SessionError::Refused {
                reason: Refusal::StaleGeneration,
                detail: None,
            });
        }
        self.authenticate(home, local, generation)?;
        self.generation = generation;
        if !standbys.is_empty() {
            self.standbys = standbys;
        }
        self.remember_homes()?;
        self.credential = None;
        self.role = role;
        Ok((
            advertisement.capabilities.contains(PROGRESS_STEPS),
            advertisement.capabilities.contains(DRIVER_DISCOVERY),
            advertisement.capabilities.contains(EXECUTION),
            advertisement.capabilities.contains(BUSY_CHECKOUT),
        ))
    }

    fn greeting(
        &self,
        transport: &impl Transport,
        nonce: &[u8; 32],
        poll: Option<&Poll>,
    ) -> Result<Message, SessionError> {
        orbist_trace::skip!("Builds the signed greeting; proofs and nonces are not traced");
        let proof = self.key.prove(&Transcript {
            nonce,
            identity: transport.local_identity(),
            role: self.role,
        })?;
        let mut advertisement = self.advertisement();
        let address = transport.local_address();
        if !address.ip().is_unspecified() {
            advertisement.address = Some(address);
        }
        if poll.is_none() || !self.role.runs_work() {
            advertisement.capabilities.remove(EXECUTION);
        }
        Ok(match &self.credential {
            Some((offer_id, secret)) => Message::PairingAccept(PairingAccept {
                offer_id: *offer_id,
                secret: *secret,
                role: self.role,
                advertisement,
                proof,
            }),
            None => Message::Hello {
                role: self.role,
                advertisement,
                proof,
            },
        })
    }

    async fn exchange_work_poll<C: Connection>(
        &mut self,
        connection: &mut C,
        local: &orbist_protocol::PeerIdentity,
        poll: &Poll,
        (permit, busy): (Option<&BrainPermit>, bool),
    ) -> Result<Option<Batch>, SessionError> {
        orbist_trace::skip!("Frequent work poll exchange; message payloads are not traced");
        let mut authenticated = poll.clone();
        authenticated.transfer = authenticated
            .transfer
            .map(|transfer| transfer.for_peer(busy));
        let now = wall_ms()?;
        if !permit.is_some_and(|p| p.valid_at(self.authenticated_generation(), Instant::now(), now))
        {
            authenticated.event = None;
            authenticated.transfer = None;
        }
        authenticated.generation = self.generation;
        self.send(connection, Message::WorkPoll(Box::new(authenticated)))
            .await?;
        match self.receive(connection).await? {
            Message::WorkBatch(batch) if batch.generation != self.generation => {
                Err(SessionError::Refused {
                    reason: Refusal::StaleGeneration,
                    detail: None,
                })
            }
            Message::WorkBatch(batch)
                if batch
                    .order
                    .as_ref()
                    .is_some_and(|order| order.worker != local.node_key) =>
            {
                Err(SessionError::Refused {
                    reason: Refusal::OutOfScope,
                    detail: None,
                })
            }
            Message::WorkBatch(batch) => Ok(Some(*batch)),
            other => Err(SessionError::from_reply(other)),
        }
    }

    fn heartbeat(&mut self) -> Message {
        orbist_trace::skip!("Frequent heartbeat construction");
        self.sequence += 1;
        Message::Heartbeat(Heartbeat {
            sequence: self.sequence,
            free_slots: self.available_slots(),
            running: self
                .attempts
                .iter()
                .filter(|(_, state)| **state == AttemptState::Running)
                .map(|(attempt, _)| attempt.clone())
                .collect(),
            health: self.health.take(),
        })
    }

    pub fn set_health(&mut self, health: HealthReport) {
        orbist_trace::skip!("Stages a local host health report for the next heartbeat");
        self.health = Some(health);
    }

    pub fn set_route(&mut self, route: impl Into<String>) {
        orbist_trace::skip!("Records the active transport route label for the next advertisement");
        self.route = Some(route.into());
    }

    pub fn set_drivers(&mut self, drivers: Vec<DriverReport>) {
        self.drivers = drivers;
        self.drivers_known_by = None;
    }

    pub fn take_control(&mut self) -> Option<ControlOrder> {
        self.control.take()
    }

    pub fn report_control(&mut self, id: u64, failure: Option<String>) {
        orbist_trace::skip!("Stages a control report for the next coordinator sync");
        self.control_report = Some((id, failure, None));
    }

    pub fn report_control_outcome(
        &mut self,
        id: u64,
        failure: Option<String>,
        outcome: Option<String>,
    ) {
        orbist_trace::skip!("Stages a control report with outcome for the next coordinator sync");
        self.control_report = Some((id, failure, outcome));
    }

    fn advertisement(&self) -> Advertisement {
        orbist_trace::skip!("Constructs a peer capability advertisement for handshake");
        let mut advertisement = Advertisement::new(self.version, CAPABILITIES);
        advertisement.route.clone_from(&self.route);
        if self.version.major < ProtocolVersion::CURRENT.major {
            advertisement.capabilities.remove(PROGRESS_STEPS);
        }
        advertisement
    }

    fn report(&self, attempts: Vec<AttemptRef>) -> Message {
        Message::ReconcileResponse {
            reports: attempts
                .into_iter()
                .map(|attempt| AttemptReport {
                    state: self.attempts.get(&attempt).cloned(),
                    attempt,
                })
                .collect(),
        }
    }

    async fn send<C: Connection>(
        &self,
        connection: &mut C,
        message: Message,
    ) -> Result<(), SessionError> {
        let envelope = Envelope {
            version: self.version,
            message,
        };
        Ok(connection.send(envelope.encode()?).await?)
    }

    async fn receive<C: Connection>(&self, connection: &mut C) -> Result<Message, SessionError> {
        let frame = tokio::time::timeout(REPLY_TIMEOUT, connection.receive())
            .await
            .map_err(|_| NetError::TimedOut)??;
        Ok(Envelope::decode(&frame)?.message)
    }
}
