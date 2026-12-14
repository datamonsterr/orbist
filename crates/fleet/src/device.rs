use std::{collections::BTreeMap, time::Duration};

use orbist_domain::tasks::AttemptRef;
use orbist_net::{Connection, NetError, Transport};
use orbist_protocol::{
    Advertisement, AttemptReport, AttemptState, DeviceKey, Envelope, Heartbeat, HomePin, Message,
    PairingAccept, PairingOffer, Progress, ProtocolVersion, Role, Transcript,
};

use crate::{CAPABILITIES, PROGRESS_STEPS, SessionError};

const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Device {
    key: DeviceKey,
    role: Role,
    version: ProtocolVersion,
    home: Option<HomePin>,
    credential: Option<([u8; 32], [u8; 32])>,
    attempts: BTreeMap<AttemptRef, AttemptState>,
    executions: u32,
    free_slots: u32,
    sequence: u64,
    watched: Option<AttemptRef>,
    progress: Option<Progress>,
}

impl Device {
    #[must_use]
    pub fn new(key: DeviceKey, role: Role) -> Self {
        Self {
            key,
            role,
            version: ProtocolVersion::CURRENT,
            home: None,
            credential: None,
            attempts: BTreeMap::new(),
            executions: 0,
            free_slots: 1,
            sequence: 0,
            watched: None,
            progress: None,
        }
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
        let state = self.attempts.get_mut(attempt)?;
        if !state.is_final() {
            *state = AttemptState::Completed {
                output: output.to_owned(),
            };
        }
        Some(())
    }

    pub async fn sync<T: Transport>(&mut self, transport: &T) -> Result<(), SessionError> {
        let home = self.home.as_ref().ok_or(SessionError::NotPaired)?;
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
        let steps = match self.receive(&mut connection).await? {
            Message::Welcome {
                advertisement,
                role,
            } => {
                self.credential = None;
                self.role = role;
                advertisement.capabilities.contains(PROGRESS_STEPS)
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
        loop {
            let reply = match self.receive(&mut connection).await? {
                Message::Idle => break,
                Message::AssignmentOffer { attempt } => self.start(attempt),
                Message::ReconcileRequest { attempts } => self.report(attempts),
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

    fn advertisement(&self) -> Advertisement {
        let mut advertisement = Advertisement::new(self.version, CAPABILITIES);
        if self.version.major < ProtocolVersion::CURRENT.major {
            advertisement.capabilities.remove(PROGRESS_STEPS);
        }
        advertisement
    }

    fn start(&mut self, attempt: AttemptRef) -> Message {
        self.attempts.entry(attempt.clone()).or_insert_with(|| {
            self.executions += 1;
            AttemptState::Running
        });
        Message::AssignmentAck {
            attempt,
            accepted: true,
        }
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
