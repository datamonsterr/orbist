use std::{collections::BTreeMap, time::Duration};

use orbist_domain::tasks::AttemptRef;
use orbist_net::{Connection, NetError, Transport};
use orbist_protocol::{
    Advertisement, AttemptReport, AttemptState, ControlOrder, DeviceKey, DriverReport, Envelope,
    Heartbeat, HomePin, Message, PairingAccept, PairingOffer, Progress, ProtocolVersion, Refusal,
    Role, Transcript,
};

use orbist_store::{Scope, Store};
use serde::{Deserialize, Serialize};

use crate::{
    CAPABILITIES, DRIVER_DISCOVERY, PROGRESS_STEPS, ReplicaError, SessionError,
    consensus::admits_generation,
    delivery::{on_offer, on_withdrawal},
    durable::put,
};

const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Serialize, Deserialize)]
enum LedgerEntry {
    Attempt {
        attempt: AttemptRef,
        state: AttemptState,
    },
    Homes {
        generation: u64,
        standbys: Vec<HomePin>,
    },
}

pub struct Device {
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
    free_slots: u32,
    sequence: u64,
    watched: Option<AttemptRef>,
    control: Option<ControlOrder>,
    control_report: Option<(u64, Option<String>)>,
    progress: Option<Progress>,
    drivers: Vec<DriverReport>,
    drivers_known_by: Option<HomePin>,
}

impl Device {
    #[must_use]
    pub fn new(key: DeviceKey, role: Role) -> Self {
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
            free_slots: 1,
            sequence: 0,
            watched: None,
            control: None,
            control_report: None,
            progress: None,
        }
    }

    pub fn persistent(key: DeviceKey, role: Role, ledger: Store) -> Result<Self, ReplicaError> {
        let mut device = Self::new(key, role);
        for record in ledger.records(Scope::Ledger)? {
            match serde_json::from_value(record.value)? {
                LedgerEntry::Attempt { attempt, state } => {
                    device.attempts.insert(attempt, state);
                }
                LedgerEntry::Homes {
                    generation,
                    standbys,
                } => {
                    device.generation = generation;
                    device.standbys = standbys;
                }
            }
        }
        device.ledger = Some(ledger);
        Ok(device)
    }

    #[must_use]
    pub fn role(&self) -> Role {
        self.role
    }

    pub fn accept_offer(&mut self, offer: PairingOffer) {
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
        self.free_slots = free_slots;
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
        if self.attempts.get(attempt)?.is_final() {
            return Some(());
        }
        let state = AttemptState::Completed {
            output: output.to_owned(),
        };
        self.note_attempt(attempt, state).ok()
    }

    fn note_attempt(
        &mut self,
        attempt: &AttemptRef,
        state: AttemptState,
    ) -> Result<(), ReplicaError> {
        let entry = LedgerEntry::Attempt {
            attempt: attempt.clone(),
            state: state.clone(),
        };
        self.note(&serde_json::to_string(attempt)?, &entry)?;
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
        let home = self.home.clone().ok_or(SessionError::NotPaired)?;
        let mut failure = match self.sync_with(transport, &home).await {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        for standby in self.standbys.clone() {
            if standby == home || !failure.allows_another_home() {
                continue;
            }
            match self.sync_with(transport, &standby).await {
                Ok(()) => {
                    self.standbys.retain(|pin| *pin != standby);
                    orbist_trace::event!("worker.failover", "generation": self.generation);
                    self.standbys.push(home);
                    self.home = Some(standby);
                    return Ok(self.remember_homes()?);
                }
                Err(error) => failure = error,
            }
        }
        Err(failure)
    }

    fn remember_homes(&self) -> Result<(), ReplicaError> {
        let entry = LedgerEntry::Homes {
            generation: self.generation,
            standbys: self.standbys.clone(),
        };
        self.note("homes", &entry)
    }

    async fn sync_with<T: Transport>(
        &mut self,
        transport: &T,
        home: &HomePin,
    ) -> Result<(), SessionError> {
        let mut connection = transport.connect(home.address, &home.identity).await?;
        let nonce = match self.receive(&mut connection).await? {
            Message::Challenge { nonce } => nonce,
            other => return Err(SessionError::from_reply(other)),
        };
        let proof = self.key.prove(&Transcript {
            nonce: &nonce,
            identity: transport.local_identity(),
            role: self.role,
        })?;
        let advertisement = self.advertisement();
        let greeting = match &self.credential {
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
        };
        self.send(&mut connection, greeting).await?;
        let (steps, discovery) = match self.receive(&mut connection).await? {
            Message::Welcome {
                advertisement,
                role,
                generation,
                standbys,
            } => {
                if !admits_generation(self.generation, generation) {
                    return Err(SessionError::Refused(Refusal::StaleGeneration));
                }
                self.generation = generation;
                if !standbys.is_empty() {
                    self.standbys = standbys;
                }
                self.remember_homes()?;
                self.credential = None;
                self.role = role;
                (
                    advertisement.capabilities.contains(PROGRESS_STEPS),
                    advertisement.capabilities.contains(DRIVER_DISCOVERY),
                )
            }
            other => return Err(SessionError::from_reply(other)),
        };
        self.sequence += 1;
        let heartbeat = Message::Heartbeat(Heartbeat {
            sequence: self.sequence,
            free_slots: self.free_slots,
            running: self
                .attempts
                .iter()
                .filter(|(_, state)| **state == AttemptState::Running)
                .map(|(attempt, _)| attempt.clone())
                .collect(),
        });
        self.send(&mut connection, heartbeat).await?;
        let mut reported = self.control_report.take();
        let mut found = (discovery && self.drivers_known_by.as_ref() != Some(home))
            .then(|| self.drivers.clone())
            .filter(|drivers| !drivers.is_empty());
        loop {
            let reply = match self.receive(&mut connection).await? {
                Message::Idle => match reported.take() {
                    Some((id, failure)) => Message::ControlReport { id, failure },
                    None => match found.take() {
                        Some(drivers) => {
                            self.drivers_known_by = Some(home.clone());
                            Message::DriversFound { drivers }
                        }
                        None => break,
                    },
                },
                Message::AssignmentOffer { attempt } => self.start(attempt)?,
                Message::AssignmentWithdrawn { attempt } => self.withdraw(attempt)?,
                Message::ReconcileRequest { attempts } => self.report(attempts),
                Message::Control(order) => {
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
        Ok(())
    }

    pub fn set_drivers(&mut self, drivers: Vec<DriverReport>) {
        self.drivers = drivers;
        self.drivers_known_by = None;
    }

    pub fn take_control(&mut self) -> Option<ControlOrder> {
        self.control.take()
    }

    pub fn report_control(&mut self, id: u64, failure: Option<String>) {
        self.control_report = Some((id, failure));
    }

    fn advertisement(&self) -> Advertisement {
        let mut advertisement = Advertisement::new(self.version, CAPABILITIES);
        if self.version.major < ProtocolVersion::CURRENT.major {
            advertisement.capabilities.remove(PROGRESS_STEPS);
        }
        advertisement
    }

    fn start(&mut self, attempt: AttemptRef) -> Result<Message, ReplicaError> {
        if let Some(state) = on_offer(self.attempts.get(&attempt)) {
            self.note_attempt(&attempt, state)?;
            self.executions += 1;
        }
        Ok(Message::AssignmentAck {
            attempt,
            accepted: true,
        })
    }

    fn withdraw(&mut self, attempt: AttemptRef) -> Result<Message, ReplicaError> {
        if let Some(state) = on_withdrawal(self.attempts.get(&attempt)) {
            self.note_attempt(&attempt, state)?;
        }
        Ok(Message::AssignmentAck {
            attempt,
            accepted: false,
        })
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
