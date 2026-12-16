use crate::{
    Capability, Destination, Id, PrivateKey, Provider, ProviderKind, Reason, Recipient, Routes,
    random,
};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
};
use zeroize::Zeroizing;

pub const RELAY_FRAME_MAX_BYTES: usize = 1024 * 1024;
pub const RELAY_PENDING_CAP: usize = 256;

const RELAY_ENVELOPE_VERSION: u8 = 1;
const RELAY_AAD_PREFIX: &[u8] = b"orbist-relay-e2e-v1";
const PATH_KIND_DIRECT: u8 = 1;
const PATH_KIND_RELAYED: u8 = 2;
const ENROLLMENT_ACTIVE: u8 = 1;
const ENROLLMENT_REVOKED: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub device: Id,
    pub recipient: Recipient,
    pub signer: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnrollmentState {
    Active,
    Revoked { epoch: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enrollment {
    pub workspace: Id,
    pub identity: DeviceIdentity,
    pub state: EnrollmentState,
    pub enrolled_epoch: u64,
}

#[derive(Clone, Copy)]
pub struct RelayPolicy<'a> {
    pub enabled: bool,
    pub routes: &'a Routes,
    pub providers: &'a [&'a dyn Provider],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RelayAvailability {
    Available {
        destination: Destination,
        inherited: bool,
    },
    Disabled,
    Unavailable {
        destination: Destination,
        reason: Reason,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RoutePath {
    Direct { endpoint: String },
    Relayed { destination: Destination },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Cursor {
    pub epoch: u64,
    pub seq: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorDecision {
    Deliver,
    Duplicate,
    Stale,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CursorTracker {
    confirmed: BTreeMap<(Id, Id), Cursor>,
}

impl CursorTracker {
    #[must_use]
    pub fn confirmed(&self, workspace: Id, peer: Id) -> Option<Cursor> {
        orbist_trace::skip!("Reads the confirmed cursor and records nothing");
        self.confirmed.get(&(workspace, peer)).copied()
    }

    pub fn accept(&mut self, workspace: Id, peer: Id, cursor: Cursor) -> CursorDecision {
        orbist_trace::skip!(
            "Per-frame cursor bookkeeping on the relay hot path, so tracing each frame would flood the recording"
        );
        let key = (workspace, peer);
        if let Some(current) = self.confirmed.get(&key).copied() {
            if cursor.epoch < current.epoch {
                return CursorDecision::Stale;
            }
            if cursor.epoch == current.epoch && cursor.seq <= current.seq {
                return CursorDecision::Duplicate;
            }
        }
        self.confirmed.insert(key, cursor);
        CursorDecision::Deliver
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllocationLease {
    pub workspace: Id,
    pub device: Id,
    pub allocation_id: Id,
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllocationRequest {
    pub workspace: Id,
    pub device: Id,
    pub allocation_id: Id,
    pub path: RoutePath,
    pub cursor: Cursor,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorAllocation {
    pub allocation_id: Id,
    pub workspace: Id,
    pub device: Id,
    pub generation: u64,
    pub path: RoutePath,
    pub cursor: Cursor,
}

impl ConnectorAllocation {
    #[must_use]
    pub fn lease(&self) -> AllocationLease {
        orbist_trace::skip!("Builds a lease value from an allocation and mutates nothing");
        AllocationLease {
            workspace: self.workspace,
            device: self.device,
            allocation_id: self.allocation_id,
            generation: self.generation,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllocationOutcome {
    pub allocation: ConnectorAllocation,
    pub replaced: Option<AllocationLease>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpgradeCandidate {
    pub lease: AllocationLease,
    pub target_path: RoutePath,
    pub verified_identity: DeviceIdentity,
    pub resume_cursor: Cursor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RelayPayloadKind {
    Command,
    Output,
    Subscription,
    Ack,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayMessage {
    pub kind: RelayPayloadKind,
    pub cursor: Cursor,
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedRelayFrame {
    pub workspace: Id,
    pub from: Id,
    pub to: Id,
    pub session_id: u32,
    pub cursor: Cursor,
    pub ciphertext: Vec<u8>,
}

pub struct RelayPeerKey {
    private: PrivateKey,
    signing: SigningKey,
}

impl RelayPeerKey {
    #[must_use]
    pub fn generate() -> Self {
        orbist_trace::skip!(
            "RelayPeerKey::generate only builds an in-memory value and no transition happens"
        );
        let seed = Zeroizing::new(random::<32>());
        Self {
            private: PrivateKey::generate(),
            signing: SigningKey::from_bytes(&seed),
        }
    }

    #[must_use]
    pub fn identity(&self, device: Id) -> DeviceIdentity {
        orbist_trace::skip!(
            "RelayPeerKey::identity is a pure read over its arguments and records nothing"
        );
        DeviceIdentity {
            device,
            recipient: self.private.public(),
            signer: self.signing.verifying_key().to_bytes(),
        }
    }

    pub fn seal_for(
        &self,
        workspace: Id,
        from: Id,
        target: DeviceIdentity,
        session_id: u32,
        message: &RelayMessage,
    ) -> Result<SealedRelayFrame, Reason> {
        orbist_trace::skip!(
            "RelayPeerKey::seal_for is a pure decision or conversion and the caller records the outcome"
        );
        if session_id == 0 || from == target.device {
            return Err(Reason::Invalid);
        }
        let plain = Zeroizing::new(serde_json::to_vec(message).map_err(|_| Reason::Invalid)?);
        let key = Zeroizing::new(random::<32>());
        let nonce = random::<24>();
        let wrapped = target.recipient.wrap(key.as_ref())?;
        let wrapped_len = u16::try_from(wrapped.len()).map_err(|_| Reason::Invalid)?;
        let aad = relay_aad(
            workspace,
            from,
            target.device,
            session_id,
            message.cursor,
            &wrapped,
        );
        let cipher = XChaCha20Poly1305::new((&*key).into());
        let body = cipher
            .encrypt(
                (&nonce).into(),
                Payload {
                    msg: &plain,
                    aad: &aad,
                },
            )
            .map_err(|_| Reason::Corrupt)?;
        let mut sign_input = Vec::with_capacity(aad.len() + nonce.len() + body.len());
        sign_input.extend_from_slice(&aad);
        sign_input.extend_from_slice(&nonce);
        sign_input.extend_from_slice(&body);
        let signature = self.signing.sign(&sign_input).to_bytes();

        let mut ciphertext =
            Vec::with_capacity(1 + 2 + wrapped.len() + nonce.len() + body.len() + signature.len());
        ciphertext.push(RELAY_ENVELOPE_VERSION);
        ciphertext.extend_from_slice(&wrapped_len.to_be_bytes());
        ciphertext.extend_from_slice(&wrapped);
        ciphertext.extend_from_slice(&nonce);
        ciphertext.extend_from_slice(&body);
        ciphertext.extend_from_slice(&signature);

        if ciphertext.len() > RELAY_FRAME_MAX_BYTES {
            return Err(Reason::Invalid);
        }
        Ok(SealedRelayFrame {
            workspace,
            from,
            to: target.device,
            session_id,
            cursor: message.cursor,
            ciphertext,
        })
    }

    pub fn open_from(
        &self,
        expected_receiver: Id,
        sender: DeviceIdentity,
        frame: &SealedRelayFrame,
    ) -> Result<RelayMessage, Reason> {
        orbist_trace::skip!(
            "RelayPeerKey::open_from is a pure decision or conversion and the caller records the outcome"
        );
        if frame.session_id == 0
            || frame.ciphertext.is_empty()
            || frame.ciphertext.len() > RELAY_FRAME_MAX_BYTES
        {
            return Err(Reason::Invalid);
        }
        if frame.from != sender.device || frame.to != expected_receiver {
            return Err(Reason::Denied);
        }
        let bytes = frame.ciphertext.as_slice();
        if bytes[0] != RELAY_ENVELOPE_VERSION {
            return Err(Reason::Incompatible);
        }
        if bytes.len() < 1 + 2 + 24 + 16 + 64 {
            return Err(Reason::Corrupt);
        }
        let wrapped_len = usize::from(u16::from_be_bytes([bytes[1], bytes[2]]));
        let wrapped_end = 3usize.checked_add(wrapped_len).ok_or(Reason::Corrupt)?;
        let nonce_end = wrapped_end.checked_add(24).ok_or(Reason::Corrupt)?;
        let sig_start = bytes.len().checked_sub(64).ok_or(Reason::Corrupt)?;
        if wrapped_len == 0 || nonce_end >= sig_start {
            return Err(Reason::Corrupt);
        }
        let wrapped = &bytes[3..wrapped_end];
        let nonce: [u8; 24] = bytes[wrapped_end..nonce_end]
            .try_into()
            .map_err(|_| Reason::Corrupt)?;
        let body = &bytes[nonce_end..sig_start];
        let sig = Signature::from_slice(&bytes[sig_start..]).map_err(|_| Reason::Corrupt)?;
        let verifier = VerifyingKey::from_bytes(&sender.signer).map_err(|_| Reason::Corrupt)?;

        let aad = relay_aad(
            frame.workspace,
            frame.from,
            frame.to,
            frame.session_id,
            frame.cursor,
            wrapped,
        );
        let mut sign_input = Vec::with_capacity(aad.len() + nonce.len() + body.len());
        sign_input.extend_from_slice(&aad);
        sign_input.extend_from_slice(&nonce);
        sign_input.extend_from_slice(body);
        verifier
            .verify_strict(&sign_input, &sig)
            .map_err(|_| Reason::Denied)?;

        let key = self.private.unwrap_secret(wrapped)?;
        let plain = Zeroizing::new(
            XChaCha20Poly1305::new_from_slice(&key)
                .map_err(|_| Reason::Corrupt)?
                .decrypt(
                    (&nonce).into(),
                    Payload {
                        msg: body,
                        aad: &aad,
                    },
                )
                .map_err(|_| Reason::Corrupt)?,
        );
        let message: RelayMessage = serde_json::from_slice(&plain).map_err(|_| Reason::Corrupt)?;
        if message.cursor != frame.cursor {
            return Err(Reason::Corrupt);
        }
        Ok(message)
    }
}

fn relay_aad(
    workspace: Id,
    from: Id,
    to: Id,
    session_id: u32,
    cursor: Cursor,
    wrapped_key: &[u8],
) -> Vec<u8> {
    orbist_trace::skip!("relay_aad is a pure read over its arguments and records nothing");
    let mut out = Vec::with_capacity(RELAY_AAD_PREFIX.len() + 8 * 5 + 4 + 4 + wrapped_key.len());
    out.extend_from_slice(RELAY_AAD_PREFIX);
    out.extend_from_slice(&workspace.get().to_be_bytes());
    out.extend_from_slice(&from.get().to_be_bytes());
    out.extend_from_slice(&to.get().to_be_bytes());
    out.extend_from_slice(&session_id.to_be_bytes());
    out.extend_from_slice(&cursor.epoch.to_be_bytes());
    out.extend_from_slice(&cursor.seq.to_be_bytes());
    let len = u32::try_from(wrapped_key.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(wrapped_key);
    out
}

fn check_sqlite_u64(value: u64) -> Result<u64, Reason> {
    orbist_trace::skip!("check_sqlite_u64 is a pure read over its arguments and records nothing");
    i64::try_from(value).map_err(|_| Reason::Invalid)?;
    Ok(value)
}

fn encode_provider_kind(kind: ProviderKind) -> u8 {
    orbist_trace::skip!(
        "encode_provider_kind is a pure read over its arguments and records nothing"
    );
    match kind {
        ProviderKind::Local => 0,
        ProviderKind::OrbistManaged => 1,
        ProviderKind::Cloudflare => 2,
        ProviderKind::Docker => 3,
    }
}

fn decode_provider_kind(raw: u8) -> Result<ProviderKind, Reason> {
    orbist_trace::skip!(
        "decode_provider_kind is a pure read over its arguments and records nothing"
    );
    match raw {
        0 => Ok(ProviderKind::Local),
        1 => Ok(ProviderKind::OrbistManaged),
        2 => Ok(ProviderKind::Cloudflare),
        3 => Ok(ProviderKind::Docker),
        _ => Err(Reason::Corrupt),
    }
}

fn validate_path(path: &RoutePath) -> Result<(), Reason> {
    orbist_trace::skip!(
        "validate_path is a pure decision or conversion and the caller records the outcome"
    );
    if let RoutePath::Direct { endpoint } = path
        && (endpoint.trim().is_empty() || endpoint.len() > 256)
    {
        return Err(Reason::Invalid);
    }
    Ok(())
}

fn authorize_path(path: &RoutePath, policy: &RelayPolicy<'_>) -> Result<(), Reason> {
    orbist_trace::skip!(
        "authorize_path is a pure decision or conversion and the caller records the outcome"
    );
    validate_path(path)?;
    if let RoutePath::Relayed { destination } = path {
        let resolved = policy
            .routes
            .relay_availability(policy.enabled, policy.providers)?;
        if resolved != *destination {
            return Err(Reason::Denied);
        }
    }
    Ok(())
}

#[must_use]
pub fn evaluate_relay_availability(policy: &RelayPolicy<'_>) -> RelayAvailability {
    orbist_trace::skip!(
        "evaluate_relay_availability is a pure decision or conversion and the caller records the outcome"
    );
    if !policy.enabled {
        return RelayAvailability::Disabled;
    }
    let effective = policy.routes.resolve(Capability::Relay, policy.providers);
    match effective.status {
        Ok(()) => RelayAvailability::Available {
            destination: effective.destination,
            inherited: effective.inherited,
        },
        Err(reason) => RelayAvailability::Unavailable {
            destination: effective.destination,
            reason,
        },
    }
}

pub struct RelayRegistry(Connection);

impl RelayRegistry {
    pub fn memory() -> Result<Self, Reason> {
        orbist_trace::skip!(
            "RelayRegistry::memory only builds an in-memory value and no transition happens"
        );
        Self::init(Connection::open_in_memory()?)
    }

    pub fn open(path: &Path) -> Result<Self, Reason> {
        orbist_trace::skip!(
            "RelayRegistry::open is a storage helper and its caller records the resulting transition"
        );
        Self::init(Connection::open(path)?)
    }

    fn init(db: Connection) -> Result<Self, Reason> {
        orbist_trace::skip!(
            "RelayRegistry::init is a storage helper and its caller records the resulting transition"
        );
        let version: u32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > 1 {
            return Err(Reason::Incompatible);
        }
        db.execute_batch(
            "BEGIN IMMEDIATE;
 CREATE TABLE IF NOT EXISTS enrollments(
   workspace INTEGER NOT NULL,
   device INTEGER NOT NULL,
   recipient BLOB NOT NULL,
   signer BLOB NOT NULL,
   state INTEGER NOT NULL,
   enrolled_epoch INTEGER NOT NULL,
   revoked_epoch INTEGER NOT NULL,
   PRIMARY KEY(workspace, device)
 );
 CREATE TABLE IF NOT EXISTS generations(
   workspace INTEGER NOT NULL,
   device INTEGER NOT NULL,
   last_generation INTEGER NOT NULL,
   PRIMARY KEY(workspace, device)
 );
 CREATE TABLE IF NOT EXISTS allocations(
   workspace INTEGER NOT NULL,
   device INTEGER NOT NULL,
   allocation_id INTEGER NOT NULL,
   generation INTEGER NOT NULL,
   path_kind INTEGER NOT NULL,
   endpoint TEXT NOT NULL,
   provider_kind INTEGER NOT NULL,
   provider_instance INTEGER NOT NULL,
   cursor_epoch INTEGER NOT NULL,
   cursor_seq INTEGER NOT NULL,
   PRIMARY KEY(workspace, device)
 );
 PRAGMA user_version=1;
 COMMIT;",
        )?;
        Ok(Self(db))
    }

    fn lock(&self) -> Result<Transaction<'_>, Reason> {
        orbist_trace::skip!(
            "RelayRegistry::lock is a storage helper and its caller records the resulting transition"
        );
        Ok(Transaction::new_unchecked(
            &self.0,
            TransactionBehavior::Immediate,
        )?)
    }

    fn load_enrollment_tx(
        tx: &Transaction<'_>,
        workspace: Id,
        device: Id,
    ) -> Result<Option<Enrollment>, Reason> {
        orbist_trace::skip!(
            "RelayRegistry::load_enrollment_tx is a storage helper and its caller records the resulting transition"
        );
        let row = tx
            .query_row(
                "SELECT recipient, signer, state, enrolled_epoch, revoked_epoch
                 FROM enrollments WHERE workspace=? AND device=?",
                params![workspace.get(), device.get()],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, u8>(2)?,
                        r.get::<_, u64>(3)?,
                        r.get::<_, u64>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((recipient_raw, signer_raw, state_raw, enrolled_epoch, revoked_epoch)) = row
        else {
            return Ok(None);
        };
        let recipient_bytes: [u8; 32] = recipient_raw.try_into().map_err(|_| Reason::Corrupt)?;
        let signer: [u8; 32] = signer_raw.try_into().map_err(|_| Reason::Corrupt)?;
        let state = match state_raw {
            ENROLLMENT_ACTIVE => EnrollmentState::Active,
            ENROLLMENT_REVOKED => EnrollmentState::Revoked {
                epoch: revoked_epoch,
            },
            _ => return Err(Reason::Corrupt),
        };
        Ok(Some(Enrollment {
            workspace,
            identity: DeviceIdentity {
                device,
                recipient: Recipient::from_bytes(recipient_bytes),
                signer,
            },
            state,
            enrolled_epoch,
        }))
    }

    fn load_allocation_tx(
        tx: &Transaction<'_>,
        workspace: Id,
        device: Id,
    ) -> Result<Option<ConnectorAllocation>, Reason> {
        orbist_trace::skip!(
            "RelayRegistry::load_allocation_tx is a storage helper and its caller records the resulting transition"
        );
        let row = tx
            .query_row(
                "SELECT allocation_id, generation, path_kind, endpoint, provider_kind, provider_instance, cursor_epoch, cursor_seq
                 FROM allocations WHERE workspace=? AND device=?",
                params![workspace.get(), device.get()],
                |r| {
                    Ok((
                        r.get::<_, u64>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, u8>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, u8>(4)?,
                        r.get::<_, u64>(5)?,
                        r.get::<_, u64>(6)?,
                        r.get::<_, u64>(7)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            allocation_id,
            generation,
            path_kind,
            endpoint,
            provider_kind,
            provider_instance,
            cursor_epoch,
            cursor_seq,
        )) = row
        else {
            return Ok(None);
        };
        let path = match path_kind {
            PATH_KIND_DIRECT => RoutePath::Direct { endpoint },
            PATH_KIND_RELAYED => RoutePath::Relayed {
                destination: Destination {
                    kind: decode_provider_kind(provider_kind)?,
                    instance: Id::new(provider_instance)?,
                },
            },
            _ => return Err(Reason::Corrupt),
        };
        Ok(Some(ConnectorAllocation {
            allocation_id: Id::new(allocation_id)?,
            workspace,
            device,
            generation,
            path,
            cursor: Cursor {
                epoch: cursor_epoch,
                seq: cursor_seq,
            },
        }))
    }

    fn next_generation_tx(tx: &Transaction<'_>, workspace: Id, device: Id) -> Result<u64, Reason> {
        orbist_trace::skip!("Transaction helper that only computes the next generation number");
        let current: u64 = tx
            .query_row(
                "SELECT last_generation FROM generations WHERE workspace=? AND device=?",
                params![workspace.get(), device.get()],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let next = current.checked_add(1).ok_or(Reason::Invalid)?;
        check_sqlite_u64(next)?;
        tx.execute(
            "INSERT OR REPLACE INTO generations(workspace, device, last_generation) VALUES(?, ?, ?)",
            params![workspace.get(), device.get(), next],
        )?;
        Ok(next)
    }

    fn save_allocation_tx(
        tx: &Transaction<'_>,
        allocation: &ConnectorAllocation,
    ) -> Result<(), Reason> {
        orbist_trace::skip!(
            "RelayRegistry::save_allocation_tx is a storage helper and its caller records the resulting transition"
        );
        check_sqlite_u64(allocation.generation)?;
        check_sqlite_u64(allocation.cursor.epoch)?;
        check_sqlite_u64(allocation.cursor.seq)?;
        let (path_kind, endpoint, provider_kind, provider_instance) = match &allocation.path {
            RoutePath::Direct { endpoint } => (PATH_KIND_DIRECT, endpoint.as_str(), 0u8, 1u64),
            RoutePath::Relayed { destination } => (
                PATH_KIND_RELAYED,
                "",
                encode_provider_kind(destination.kind),
                destination.instance.get(),
            ),
        };
        tx.execute(
            "INSERT OR REPLACE INTO allocations(
                workspace, device, allocation_id, generation, path_kind, endpoint,
                provider_kind, provider_instance, cursor_epoch, cursor_seq
             ) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                allocation.workspace.get(),
                allocation.device.get(),
                allocation.allocation_id.get(),
                allocation.generation,
                path_kind,
                endpoint,
                provider_kind,
                provider_instance,
                allocation.cursor.epoch,
                allocation.cursor.seq,
            ],
        )?;
        Ok(())
    }

    pub fn enroll(
        &self,
        workspace: Id,
        identity: DeviceIdentity,
        epoch: u64,
    ) -> Result<Enrollment, Reason> {
        orbist_trace::skip!(
            "Registry storage step; the runtime wrapper records the device enrollment"
        );
        if epoch == 0 {
            return Err(Reason::Invalid);
        }
        check_sqlite_u64(epoch)?;
        VerifyingKey::from_bytes(&identity.signer).map_err(|_| Reason::Invalid)?;
        let tx = self.lock()?;
        if let Some(existing) = Self::load_enrollment_tx(&tx, workspace, identity.device)? {
            match existing.state {
                EnrollmentState::Active => {
                    if existing.identity == identity {
                        return Ok(existing);
                    }
                    return Err(Reason::Conflict);
                }
                EnrollmentState::Revoked {
                    epoch: revoked_epoch,
                } => {
                    if epoch <= revoked_epoch || existing.identity == identity {
                        return Err(Reason::Denied);
                    }
                }
            }
        }
        let enrollment = Enrollment {
            workspace,
            identity,
            state: EnrollmentState::Active,
            enrolled_epoch: epoch,
        };
        tx.execute(
            "INSERT OR REPLACE INTO enrollments(
                workspace, device, recipient, signer, state, enrolled_epoch, revoked_epoch
             ) VALUES(?, ?, ?, ?, ?, ?, 0)",
            params![
                workspace.get(),
                identity.device.get(),
                identity.recipient.to_bytes().as_slice(),
                identity.signer.as_slice(),
                ENROLLMENT_ACTIVE,
                epoch,
            ],
        )?;
        let _generation = Self::next_generation_tx(&tx, workspace, identity.device)?;
        tx.commit()?;
        Ok(enrollment)
    }

    pub fn enrollment(&self, workspace: Id, device: Id) -> Result<Option<Enrollment>, Reason> {
        orbist_trace::skip!("Read-only enrollment lookup");
        let tx = Transaction::new_unchecked(&self.0, TransactionBehavior::Deferred)?;
        Self::load_enrollment_tx(&tx, workspace, device)
    }

    pub fn active_allocation(
        &self,
        workspace: Id,
        device: Id,
    ) -> Result<Option<ConnectorAllocation>, Reason> {
        orbist_trace::skip!("Read-only lookup of the live allocation");
        let tx = Transaction::new_unchecked(&self.0, TransactionBehavior::Deferred)?;
        Self::load_allocation_tx(&tx, workspace, device)
    }

    pub fn revoke(&self, workspace: Id, device: Id, epoch: u64) -> Result<(), Reason> {
        orbist_trace::skip!(
            "Registry storage step; the runtime wrapper records the device revocation"
        );
        if epoch == 0 {
            return Err(Reason::Invalid);
        }
        check_sqlite_u64(epoch)?;
        let tx = self.lock()?;
        let existing = Self::load_enrollment_tx(&tx, workspace, device)?.ok_or(Reason::Denied)?;
        let next_epoch = match existing.state {
            EnrollmentState::Active => epoch.max(existing.enrolled_epoch),
            EnrollmentState::Revoked { epoch: prior } => epoch.max(prior),
        };
        check_sqlite_u64(next_epoch)?;
        tx.execute(
            "UPDATE enrollments SET state=?, revoked_epoch=? WHERE workspace=? AND device=?",
            params![
                ENROLLMENT_REVOKED,
                next_epoch,
                workspace.get(),
                device.get()
            ],
        )?;
        tx.execute(
            "DELETE FROM allocations WHERE workspace=? AND device=?",
            params![workspace.get(), device.get()],
        )?;
        let _generation = Self::next_generation_tx(&tx, workspace, device)?;
        tx.commit()?;
        Ok(())
    }

    pub fn allocate_connector(
        &self,
        request: AllocationRequest,
        policy: &RelayPolicy<'_>,
    ) -> Result<AllocationOutcome, Reason> {
        orbist_trace::skip!(
            "Registry storage step; the runtime wrapper records the connector request"
        );
        check_sqlite_u64(request.cursor.epoch)?;
        check_sqlite_u64(request.cursor.seq)?;
        authorize_path(&request.path, policy)?;
        let tx = self.lock()?;
        let enrollment = Self::load_enrollment_tx(&tx, request.workspace, request.device)?
            .ok_or(Reason::Denied)?;
        if enrollment.state != EnrollmentState::Active {
            return Err(Reason::Denied);
        }
        let replaced =
            Self::load_allocation_tx(&tx, request.workspace, request.device)?.map(|a| a.lease());
        let generation = Self::next_generation_tx(&tx, request.workspace, request.device)?;
        let allocation = ConnectorAllocation {
            allocation_id: request.allocation_id,
            workspace: request.workspace,
            device: request.device,
            generation,
            path: request.path,
            cursor: request.cursor,
        };
        Self::save_allocation_tx(&tx, &allocation)?;
        tx.commit()?;
        Ok(AllocationOutcome {
            allocation,
            replaced,
        })
    }

    pub fn release_connector(&self, lease: AllocationLease) -> Result<(), Reason> {
        orbist_trace::skip!(
            "Registry storage step; the runtime wrapper records the connector release"
        );
        let tx = self.lock()?;
        let active = Self::load_allocation_tx(&tx, lease.workspace, lease.device)?;
        let Some(current) = active else {
            return Err(Reason::Stale);
        };
        if current.allocation_id != lease.allocation_id || current.generation != lease.generation {
            return Err(Reason::Stale);
        }
        tx.execute(
            "DELETE FROM allocations WHERE workspace=? AND device=?",
            params![lease.workspace.get(), lease.device.get()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn advance_cursor(&self, lease: AllocationLease, cursor: Cursor) -> Result<Cursor, Reason> {
        orbist_trace::skip!(
            "Per-frame cursor persistence; the runtime records accepted cursors once"
        );
        check_sqlite_u64(cursor.epoch)?;
        check_sqlite_u64(cursor.seq)?;
        let tx = self.lock()?;
        let enrollment =
            Self::load_enrollment_tx(&tx, lease.workspace, lease.device)?.ok_or(Reason::Denied)?;
        if enrollment.state != EnrollmentState::Active {
            return Err(Reason::Denied);
        }
        let mut current =
            Self::load_allocation_tx(&tx, lease.workspace, lease.device)?.ok_or(Reason::Stale)?;
        if current.allocation_id != lease.allocation_id || current.generation != lease.generation {
            return Err(Reason::Stale);
        }
        if cursor < current.cursor {
            return Err(Reason::Stale);
        }
        current.cursor = cursor;
        Self::save_allocation_tx(&tx, &current)?;
        tx.commit()?;
        Ok(current.cursor)
    }

    pub fn prepare_upgrade(
        &self,
        lease: AllocationLease,
        target_path: RoutePath,
        observed_identity: DeviceIdentity,
        resume_cursor: Cursor,
        policy: &RelayPolicy<'_>,
    ) -> Result<UpgradeCandidate, Reason> {
        orbist_trace::skip!(
            "Registry storage step; the runtime wrapper records the prepared upgrade"
        );
        check_sqlite_u64(resume_cursor.epoch)?;
        check_sqlite_u64(resume_cursor.seq)?;
        authorize_path(&target_path, policy)?;
        let tx = Transaction::new_unchecked(&self.0, TransactionBehavior::Deferred)?;
        let enrollment =
            Self::load_enrollment_tx(&tx, lease.workspace, lease.device)?.ok_or(Reason::Denied)?;
        if enrollment.state != EnrollmentState::Active || enrollment.identity != observed_identity {
            return Err(Reason::Denied);
        }
        let current =
            Self::load_allocation_tx(&tx, lease.workspace, lease.device)?.ok_or(Reason::Stale)?;
        if current.allocation_id != lease.allocation_id || current.generation != lease.generation {
            return Err(Reason::Stale);
        }
        if resume_cursor < current.cursor {
            return Err(Reason::Stale);
        }
        Ok(UpgradeCandidate {
            lease,
            target_path,
            verified_identity: observed_identity,
            resume_cursor,
        })
    }

    pub fn commit_upgrade(
        &self,
        candidate: UpgradeCandidate,
        next_allocation_id: Id,
        policy: &RelayPolicy<'_>,
    ) -> Result<ConnectorAllocation, Reason> {
        orbist_trace::skip!(
            "Registry storage step; the runtime wrapper records the committed upgrade"
        );
        authorize_path(&candidate.target_path, policy)?;
        let tx = self.lock()?;
        let lease = candidate.lease;
        let enrollment =
            Self::load_enrollment_tx(&tx, lease.workspace, lease.device)?.ok_or(Reason::Denied)?;
        if enrollment.state != EnrollmentState::Active
            || enrollment.identity != candidate.verified_identity
        {
            return Err(Reason::Denied);
        }
        let current =
            Self::load_allocation_tx(&tx, lease.workspace, lease.device)?.ok_or(Reason::Stale)?;
        if current.allocation_id != lease.allocation_id || current.generation != lease.generation {
            return Err(Reason::Stale);
        }
        let generation = Self::next_generation_tx(&tx, lease.workspace, lease.device)?;
        let upgraded = ConnectorAllocation {
            allocation_id: next_allocation_id,
            workspace: lease.workspace,
            device: lease.device,
            generation,
            path: candidate.target_path,
            cursor: current.cursor.max(candidate.resume_cursor),
        };
        Self::save_allocation_tx(&tx, &upgraded)?;
        tx.commit()?;
        Ok(upgraded)
    }

    pub fn verify_lease(
        &self,
        lease: AllocationLease,
    ) -> Result<(Enrollment, ConnectorAllocation), Reason> {
        orbist_trace::skip!("Pure lease validation; callers act on the Result");
        let tx = Transaction::new_unchecked(&self.0, TransactionBehavior::Deferred)?;
        let enrollment =
            Self::load_enrollment_tx(&tx, lease.workspace, lease.device)?.ok_or(Reason::Denied)?;
        if enrollment.state != EnrollmentState::Active {
            return Err(Reason::Denied);
        }
        let current =
            Self::load_allocation_tx(&tx, lease.workspace, lease.device)?.ok_or(Reason::Stale)?;
        if current.allocation_id != lease.allocation_id || current.generation != lease.generation {
            return Err(Reason::Stale);
        }
        Ok((enrollment, current))
    }
}

#[derive(Default)]
pub struct RelayPassthrough {
    queues: BTreeMap<(Id, Id), VecDeque<SealedRelayFrame>>,
}

impl RelayPassthrough {
    #[must_use]
    pub fn new() -> Self {
        orbist_trace::skip!(
            "RelayPassthrough::new only builds an in-memory value and no transition happens"
        );
        Self::default()
    }

    #[must_use]
    pub fn pending_count(&self, workspace: Id, device: Id) -> usize {
        orbist_trace::skip!(
            "RelayPassthrough::pending_count is a pure read over its arguments and records nothing"
        );
        self.queues
            .get(&(workspace, device))
            .map_or(0, VecDeque::len)
    }

    pub fn forward(
        &mut self,
        registry: &RelayRegistry,
        sender_lease: AllocationLease,
        frame: SealedRelayFrame,
        policy: &RelayPolicy<'_>,
    ) -> Result<(), Reason> {
        orbist_trace::skip!(
            "Per-frame forwarding on the relay hot path, so a trace per frame would flood the recording"
        );
        if frame.session_id == 0
            || frame.ciphertext.is_empty()
            || frame.ciphertext.len() > RELAY_FRAME_MAX_BYTES
            || frame.from == frame.to
            || frame.workspace != sender_lease.workspace
            || frame.from != sender_lease.device
        {
            return Err(Reason::Invalid);
        }
        let (_, sender_alloc) = registry.verify_lease(sender_lease)?;
        let RoutePath::Relayed { destination } = sender_alloc.path else {
            return Err(Reason::Invalid);
        };
        let resolved = policy
            .routes
            .relay_availability(policy.enabled, policy.providers)?;
        if resolved != destination {
            return Err(Reason::Denied);
        }
        let recipient_enrollment = registry
            .enrollment(frame.workspace, frame.to)?
            .ok_or(Reason::Denied)?;
        if recipient_enrollment.state != EnrollmentState::Active {
            return Err(Reason::Denied);
        }
        let recipient_alloc = registry
            .active_allocation(frame.workspace, frame.to)?
            .ok_or(Reason::Offline)?;
        if let RoutePath::Relayed {
            destination: target_dest,
        } = recipient_alloc.path
            && target_dest != resolved
        {
            return Err(Reason::Denied);
        }
        let queue = self.queues.entry((frame.workspace, frame.to)).or_default();
        if queue.len() >= RELAY_PENDING_CAP {
            return Err(Reason::FairUse);
        }
        queue.push_back(frame);
        Ok(())
    }

    pub fn drain(
        &mut self,
        registry: &RelayRegistry,
        receiver_lease: AllocationLease,
    ) -> Result<Vec<SealedRelayFrame>, Reason> {
        orbist_trace::skip!(
            "Per-poll queue drain on the relay hot path; the runtime wrapper owns the decision"
        );
        let _verified = registry.verify_lease(receiver_lease)?;
        let Some(queue) = self
            .queues
            .get_mut(&(receiver_lease.workspace, receiver_lease.device))
        else {
            return Ok(Vec::new());
        };
        Ok(queue.drain(..).collect())
    }

    pub fn drop_for_device(&mut self, workspace: Id, device: Id) {
        orbist_trace::event!("relay.frames_dropped");
        self.queues.remove(&(workspace, device));
    }
}
