use crate::{Id, Reason, check};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, OsRng, Payload, rand_core::RngCore},
};
use crypto_box::{PublicKey, SecretKey};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path};
use zeroize::Zeroizing;

pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut buf = [0; N];
    OsRng.fill_bytes(&mut buf);
    buf
}

#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, serde::Serialize, serde::Deserialize,
)]
pub struct Recipient([u8; 32]);

impl Recipient {
    pub fn wrap(self, bytes: &[u8]) -> Result<Vec<u8>, Reason> {
        check(bytes)?;
        PublicKey::from(self.0)
            .seal(&mut OsRng, bytes)
            .map_err(|_| Reason::Corrupt)
    }
    #[must_use]
    pub(crate) fn to_bytes(self) -> [u8; 32] {
        orbist_trace::skip!(
            "Recipient::to_bytes is a pure decision or conversion and the caller records the outcome"
        );
        self.0
    }
    #[must_use]
    pub(crate) fn from_bytes(bytes: [u8; 32]) -> Self {
        orbist_trace::skip!(
            "Recipient::from_bytes is a pure decision or conversion and the caller records the outcome"
        );
        Self(bytes)
    }
}

pub struct PrivateKey(SecretKey);
impl PrivateKey {
    #[must_use]
    pub fn generate() -> Self {
        Self(SecretKey::generate(&mut OsRng))
    }
    #[must_use]
    pub fn public(&self) -> Recipient {
        Recipient(*self.0.public_key().as_bytes())
    }
    pub fn unwrap_secret(&self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, Reason> {
        check(bytes)?;
        self.0
            .unseal(bytes)
            .map(Zeroizing::new)
            .map_err(|_| Reason::Locked)
    }
    pub fn from_vault(bytes: &[u8]) -> Result<Self, Reason> {
        SecretKey::from_slice(bytes)
            .map(Self)
            .map_err(|_| Reason::Locked)
    }
    #[must_use]
    pub fn offline_kit(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.0.to_bytes())
    }
}

pub struct Custody {
    workspace: Id,
    key: Zeroizing<[u8; 32]>,
    signer: Option<SigningKey>,
    genesis: VerifyingKey,
    verifier: VerifyingKey,
    rotations: Vec<Rotation>,
    local: Zeroizing<[u8; 32]>,
    legacy: Option<Zeroizing<[u8; 32]>>,
    epoch: u64,
    recovery: Recipient,
    devices: BTreeSet<Recipient>,
    writers: BTreeSet<Recipient>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pin {
    pub workspace: Id,
    signer: VerifyingKey,
}
pub struct Isolation {
    pub historical_exposure: bool,
}

pub struct Lease {
    pin: Pin,
    holder: Recipient,
    epoch: u64,
    revision: u64,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Rotation {
    epoch: u64,
    signer: [u8; 32],
    proof: Vec<u8>,
}

const MAX_ROTATIONS: usize = 256;

fn rotation_message(workspace: Id, epoch: u64, signer: &[u8; 32]) -> Vec<u8> {
    let mut out = b"orbist-signer-rotation-v1".to_vec();
    out.extend(workspace.0.to_be_bytes());
    out.extend(epoch.to_be_bytes());
    out.extend(signer);
    out
}

#[derive(Serialize, Deserialize)]
struct Rekey {
    epoch: u64,
    key: [u8; 32],
    signer: Option<[u8; 32]>,
    rotations: Vec<Rotation>,
    devices: BTreeSet<Recipient>,
    writers: BTreeSet<Recipient>,
}

#[derive(Serialize, Deserialize)]
struct Header {
    workspace: Id,
    epoch: u64,
    revision: u64,
    parent: u64,
    nonce: [u8; 24],
    wrappers: Vec<([u8; 32], Vec<u8>)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rotations: Vec<Rotation>,
}

impl Custody {
    #[must_use]
    pub fn new(workspace: Id, recovery: Recipient) -> Self {
        let signer = SigningKey::from_bytes(&Zeroizing::new(random()));
        Self {
            workspace,
            recovery,
            key: Zeroizing::new(random()),
            genesis: signer.verifying_key(),
            verifier: signer.verifying_key(),
            rotations: Vec::new(),
            signer: Some(signer),
            local: Zeroizing::new(random()),
            legacy: None,
            epoch: 1,
            devices: BTreeSet::new(),
            writers: BTreeSet::new(),
        }
    }
    #[must_use]
    pub fn pin(&self) -> Pin {
        Pin {
            workspace: self.workspace,
            signer: self.genesis,
        }
    }
    #[must_use]
    pub fn can_sign(&self) -> bool {
        self.signer.is_some()
    }
    pub fn authorize_writer(&mut self, device: Recipient) -> Result<(), Reason> {
        if self.signer.is_none() || device == self.recovery {
            return Err(Reason::Denied);
        }
        if !self.devices.contains(&device) {
            self.authorize(device)?;
        }
        self.writers.insert(device);
        Ok(())
    }
    pub fn signer_grant(&self, device: Recipient) -> Result<Vec<u8>, Reason> {
        let signer = self.signer.as_ref().ok_or(Reason::Denied)?;
        if !self.writers.contains(&device) {
            return Err(Reason::Denied);
        }
        device.wrap(signer.as_bytes())
    }
    pub fn accept_signer(&mut self, proof: &PrivateKey, grant: &[u8]) -> Result<(), Reason> {
        if !self.writers.contains(&proof.public()) {
            return Err(Reason::Denied);
        }
        let seed = proof.unwrap_secret(grant)?;
        let signer =
            SigningKey::from_bytes(seed.as_slice().try_into().map_err(|_| Reason::Corrupt)?);
        if signer.verifying_key() != self.verifier {
            return Err(Reason::Denied);
        }
        self.signer = Some(signer);
        Ok(())
    }
    #[must_use]
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn authorize(&mut self, device: Recipient) -> Result<(), Reason> {
        if device == self.recovery || self.devices.len() >= 256 || !self.devices.insert(device) {
            return Err(Reason::Denied);
        }
        Ok(())
    }
    fn rotate(&mut self) {
        self.epoch += 1;
        self.key = Zeroizing::new(random());
    }
    pub fn revoke(&mut self, device: Recipient) -> Result<(), Reason> {
        if !self.devices.contains(&device) {
            return Err(Reason::Denied);
        }
        let successor = if self.writers.contains(&device) {
            let old = self.signer.as_ref().ok_or(Reason::Denied)?;
            if self.rotations.len() >= MAX_ROTATIONS {
                return Err(Reason::Denied);
            }
            let next = SigningKey::from_bytes(&Zeroizing::new(random()));
            let public = next.verifying_key().to_bytes();
            let epoch = self.epoch + 1;
            let proof = old
                .sign(&rotation_message(self.workspace, epoch, &public))
                .to_bytes()
                .to_vec();
            Some((
                next,
                Rotation {
                    epoch,
                    signer: public,
                    proof,
                },
            ))
        } else {
            None
        };
        self.devices.remove(&device);
        self.writers.remove(&device);
        self.rotate();
        if let Some((next, rotation)) = successor {
            self.verifier = next.verifying_key();
            self.signer = Some(next);
            self.rotations.push(rotation);
        }
        Ok(())
    }
    pub fn rekey_grant(&self, device: Recipient) -> Result<Vec<u8>, Reason> {
        if !self.devices.contains(&device) {
            return Err(Reason::Denied);
        }
        let signer = self
            .signer
            .as_ref()
            .filter(|_| self.writers.contains(&device))
            .map(|s| *s.as_bytes());
        let grant = Zeroizing::new(
            serde_json::to_vec(&Rekey {
                epoch: self.epoch,
                key: *self.key,
                signer,
                rotations: self.rotations.clone(),
                devices: self.devices.clone(),
                writers: self.writers.clone(),
            })
            .map_err(|_| Reason::Invalid)?,
        );
        device.wrap(&grant)
    }
    pub fn accept_rekey(&mut self, proof: &PrivateKey, grant: &[u8]) -> Result<(), Reason> {
        let me = proof.public();
        if !self.devices.contains(&me) {
            return Err(Reason::Denied);
        }
        let plain = proof.unwrap_secret(grant)?;
        let mut update: Rekey = serde_json::from_slice(&plain).map_err(|_| Reason::Corrupt)?;
        let key = Zeroizing::new(update.key);
        update.key.fill(0);
        let seed = update.signer.take().map(Zeroizing::new);
        let tip = self
            .pin()
            .signer_at(&update.rotations, update.epoch)
            .map_err(|_| Reason::Denied)?;
        let signer = seed
            .map(|s| SigningKey::from_bytes(&s))
            .filter(|s| s.verifying_key() == tip);
        if update.epoch <= self.epoch
            || !update.rotations.starts_with(&self.rotations)
            || !update.devices.contains(&me)
            || !update.writers.is_subset(&update.devices)
            || update.writers.contains(&me) != signer.is_some()
        {
            return Err(Reason::Denied);
        }
        self.epoch = update.epoch;
        self.key = key;
        self.verifier = tip;
        self.signer = signer;
        self.rotations = update.rotations;
        self.devices = update.devices;
        self.writers = update.writers;
        Ok(())
    }
    pub fn isolate(
        &mut self,
        current: &PrivateKey,
        isolated: &PrivateKey,
    ) -> Result<Isolation, Reason> {
        let next = isolated.public();
        if current.public() != self.recovery
            || next == self.recovery
            || self.devices.contains(&next)
        {
            return Err(Reason::Denied);
        }
        self.recovery = next;
        self.rotate();
        Ok(Isolation {
            historical_exposure: true,
        })
    }
    pub fn lease(&self, holder: Recipient, revision: u64) -> Result<Lease, Reason> {
        if !self.devices.contains(&holder) {
            return Err(Reason::Denied);
        }
        Ok(Lease {
            pin: self.pin(),
            holder,
            revision,
            epoch: self.epoch,
        })
    }
    pub fn validate(&self, lease: &Lease, revision: u64) -> Result<(), Reason> {
        if lease.pin != self.pin()
            || lease.epoch != self.epoch
            || lease.revision != revision
            || !self.devices.contains(&lease.holder)
        {
            return Err(Reason::Stale);
        }
        Ok(())
    }
    pub fn seal(&self, revision: u64, parent: u64, plain: &[u8]) -> Result<Vec<u8>, Reason> {
        let signer = self.signer.as_ref().ok_or(Reason::Denied)?;
        check(plain)?;
        if parent.checked_add(1) != Some(revision) {
            return Err(Reason::Stale);
        }
        let nonce = random();
        let wrappers = self
            .devices
            .iter()
            .chain([&self.recovery])
            .map(|r| Ok((r.0, r.wrap(self.key.as_ref())?)))
            .collect::<Result<_, Reason>>()?;
        let header = serde_json::to_vec(&Header {
            workspace: self.workspace,
            epoch: self.epoch,
            revision,
            parent,
            nonce,
            wrappers,
            rotations: self.rotations.clone(),
        })
        .map_err(|_| Reason::Invalid)?;
        let len = u32::try_from(header.len()).map_err(|_| Reason::Invalid)?;
        let mut out = vec![1];
        out.extend(len.to_be_bytes());
        out.extend(header);
        let cipher = XChaCha20Poly1305::new((&*self.key).into());
        let body = cipher
            .encrypt(
                (&nonce).into(),
                Payload {
                    msg: plain,
                    aad: &out,
                },
            )
            .map_err(|_| Reason::Corrupt)?;
        out.extend(body);
        out.extend(signer.sign(&out).to_bytes());
        check(&out)?;
        Ok(out)
    }
}

impl Pin {
    fn signer_at(self, rotations: &[Rotation], epoch: u64) -> Result<VerifyingKey, Reason> {
        if rotations.len() > MAX_ROTATIONS {
            return Err(Reason::Corrupt);
        }
        let (mut current, mut selected, mut last) = (self.signer, self.signer, 1);
        for rotation in rotations {
            let next = VerifyingKey::from_bytes(&rotation.signer).map_err(|_| Reason::Corrupt)?;
            current
                .verify_strict(
                    &rotation_message(self.workspace, rotation.epoch, &rotation.signer),
                    &Signature::from_slice(&rotation.proof).map_err(|_| Reason::Corrupt)?,
                )
                .map_err(|_| Reason::Corrupt)?;
            if rotation.epoch <= last {
                return Err(Reason::Corrupt);
            }
            if rotation.epoch <= epoch {
                selected = next;
            }
            current = next;
            last = rotation.epoch;
        }
        Ok(selected)
    }
    fn verify(self, bytes: &[u8]) -> Result<(Header, usize), Reason> {
        check(bytes)?;
        if bytes[0] != 1 {
            return Err(Reason::Incompatible);
        }
        if bytes.len() < 85 {
            return Err(Reason::Corrupt);
        }
        let size =
            u32::from_be_bytes(bytes[1..5].try_into().map_err(|_| Reason::Corrupt)?) as usize;
        if size > 256 * 1024 || size > bytes.len() - 85 {
            return Err(Reason::Corrupt);
        }
        let (body, sig) = bytes.split_at(bytes.len() - 64);
        let h: Header = serde_json::from_slice(&body[5..5 + size]).map_err(|_| Reason::Corrupt)?;
        self.signer_at(&h.rotations, h.epoch)?
            .verify_strict(
                body,
                &Signature::from_slice(sig).map_err(|_| Reason::Corrupt)?,
            )
            .map_err(|_| Reason::Corrupt)?;
        if h.workspace != self.workspace
            || h.parent.checked_add(1) != Some(h.revision)
            || h.epoch == 0
        {
            return Err(Reason::Stale);
        }
        Ok((h, 5 + size))
    }
    #[must_use]
    pub fn encode(self) -> [u8; 40] {
        let mut out = [0; 40];
        out[..8].copy_from_slice(&self.workspace.0.to_be_bytes());
        out[8..].copy_from_slice(&self.signer.to_bytes());
        out
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, Reason> {
        let bytes: &[u8; 40] = bytes.try_into().map_err(|_| Reason::Corrupt)?;
        let workspace = u64::from_be_bytes(bytes[..8].try_into().map_err(|_| Reason::Corrupt)?);
        let signer = VerifyingKey::from_bytes(bytes[8..].try_into().map_err(|_| Reason::Corrupt)?)
            .map_err(|_| Reason::Corrupt)?;
        Ok(Self {
            workspace: Id::new(workspace)?,
            signer,
        })
    }
    pub fn revision(self, bytes: &[u8]) -> Result<u64, Reason> {
        Ok(self.verify(bytes)?.0.revision)
    }
    pub fn open(
        self,
        proof: &PrivateKey,
        revision: u64,
        bytes: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, Reason> {
        let (h, start) = self.verify(bytes)?;
        if h.revision != revision {
            return Err(Reason::Stale);
        }
        let recipient = proof.public();
        let (_, wrapped) = h
            .wrappers
            .iter()
            .find(|(r, _)| *r == recipient.0)
            .ok_or(Reason::Locked)?;
        let key = proof.unwrap_secret(wrapped)?;
        XChaCha20Poly1305::new_from_slice(&key)
            .map_err(|_| Reason::Corrupt)?
            .decrypt(
                (&h.nonce).into(),
                Payload {
                    msg: &bytes[start..bytes.len() - 64],
                    aad: &bytes[..start],
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| Reason::Corrupt)
    }
}

pub struct HighWater(Connection);

impl std::fmt::Debug for HighWater {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HighWater")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Forward {
    Chain,
    Any,
}

impl HighWater {
    pub fn open(path: &Path) -> Result<Self, Reason> {
        let db = Connection::open(path)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS marks(workspace INTEGER PRIMARY KEY,revision INTEGER,epoch INTEGER,digest BLOB)")?;
        let columns = db
            .prepare("SELECT name FROM pragma_table_info('marks')")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        if !columns.iter().any(|c| c == "rotations") {
            db.execute_batch("ALTER TABLE marks ADD COLUMN rotations INTEGER NOT NULL DEFAULT 0; ALTER TABLE marks ADD COLUMN tip BLOB")?;
        }
        Ok(Self(db))
    }

    fn judge(
        tx: &rusqlite::Transaction<'_>,
        header: &Header,
        digest: &[u8],
        forward: Forward,
    ) -> Result<(), Reason> {
        let mark = tx
            .query_row(
                "SELECT revision,epoch,digest,rotations,tip FROM marks WHERE workspace=?",
                [header.workspace.0],
                |row| {
                    Ok((
                        row.get::<_, u64>(0)?,
                        row.get::<_, u64>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, usize>(3)?,
                        row.get::<_, Option<Vec<u8>>>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((rev, epoch, previous, known, tip)) = mark else {
            return Ok(());
        };
        if known > 0
            && header
                .rotations
                .get(known - 1)
                .is_none_or(|r| Some(r.signer.as_slice()) != tip.as_deref())
        {
            return Err(Reason::Stale);
        }
        let same = rev == header.revision && previous == digest;
        let ordered = match forward {
            Forward::Chain => header.parent == rev,
            Forward::Any => header.revision > rev,
        };
        if header.epoch < epoch || !(same || ordered) {
            return Err(Reason::Stale);
        }
        Ok(())
    }

    fn commit(tx: rusqlite::Transaction<'_>, header: &Header, digest: &[u8]) -> Result<(), Reason> {
        tx.execute(
            "INSERT OR REPLACE INTO marks(workspace,revision,epoch,digest,rotations,tip) VALUES(?,?,?,?,?,?)",
            params![
                header.workspace.0,
                header.revision,
                header.epoch,
                digest,
                header.rotations.len(),
                header.rotations.last().map(|r| r.signer.to_vec())
            ],
        )?;
        Ok(tx.commit()?)
    }

    pub fn accept(
        &mut self,
        pin: Pin,
        proof: &PrivateKey,
        bytes: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, Reason> {
        let (h, _) = pin.verify(bytes)?;
        let digest = Sha256::digest(bytes);
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::judge(&tx, &h, &digest, Forward::Chain)?;
        let data = pin.open(proof, h.revision, bytes)?;
        Self::commit(tx, &h, &digest)?;
        Ok(data)
    }

    pub fn check(&self, pin: Pin, bytes: &[u8]) -> Result<(), Reason> {
        let (h, _) = pin.verify(bytes)?;
        let digest = Sha256::digest(bytes);
        let tx = Transaction::new_unchecked(&self.0, TransactionBehavior::Deferred)?;
        Self::judge(&tx, &h, &digest, Forward::Any)
    }

    pub fn restore(
        &mut self,
        pin: Pin,
        proof: &PrivateKey,
        bytes: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, Reason> {
        let (h, _) = pin.verify(bytes)?;
        let digest = Sha256::digest(bytes);
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::judge(&tx, &h, &digest, Forward::Any)?;
        let data = pin.open(proof, h.revision, bytes)?;
        Self::commit(tx, &h, &digest)?;
        Ok(data)
    }

    pub fn record(&mut self, pin: Pin, bytes: &[u8]) -> Result<(), Reason> {
        let (h, _) = pin.verify(bytes)?;
        let digest = Sha256::digest(bytes);
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::judge(&tx, &h, &digest, Forward::Any)?;
        Self::commit(tx, &h, &digest)
    }
}

impl Custody {
    pub fn verify_pending(&self, revision: u64, bytes: &[u8]) -> Result<(), Reason> {
        let (header, _) = self.pin().verify(bytes)?;
        if header.epoch != self.epoch
            || header.revision != revision
            || header.rotations != self.rotations
        {
            return Err(Reason::Stale);
        }
        Ok(())
    }
}

const VAULT: &[u8; 16] = b"orbist-custody-2";
const WRITER: u8 = 1;
const LEGACY: u8 = 2;
const LEGACY_LABEL: &[u8] = b"orbist-sync-local-key-v1";
const LEGACY_AAD: &[u8] = b"orbist-sync-state-v1";
const LOCAL_AAD: &[u8] = b"orbist-sync-state-v2";

type Metadata = (
    Id,
    u64,
    Recipient,
    BTreeSet<Recipient>,
    BTreeSet<Recipient>,
    [u8; 32],
);
type Rotated = (
    Id,
    u64,
    Recipient,
    BTreeSet<Recipient>,
    BTreeSet<Recipient>,
    [u8; 32],
    [u8; 32],
    Vec<Rotation>,
);

fn metadata(rest: &[u8]) -> Result<Rotated, Reason> {
    if let Ok(rotated) = serde_json::from_slice(rest) {
        return Ok(rotated);
    }
    let (workspace, epoch, recovery, devices, writers, verifier): Metadata =
        serde_json::from_slice(rest).map_err(|_| Reason::Corrupt)?;
    Ok((
        workspace,
        epoch,
        recovery,
        devices,
        writers,
        verifier,
        verifier,
        Vec::new(),
    ))
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], Reason> {
    let (head, rest) = bytes.split_at_checked(N).ok_or(Reason::Locked)?;
    *bytes = rest;
    head.try_into().map_err(|_| Reason::Locked)
}

impl Custody {
    fn record(&self, writer: bool) -> Result<Zeroizing<Vec<u8>>, Reason> {
        let signer = self.signer.as_ref().filter(|_| writer);
        let metadata = if self.rotations.is_empty() {
            serde_json::to_vec(&(
                self.workspace,
                self.epoch,
                self.recovery,
                &self.devices,
                &self.writers,
                self.verifier.to_bytes(),
            ))
        } else {
            serde_json::to_vec(&(
                self.workspace,
                self.epoch,
                self.recovery,
                &self.devices,
                &self.writers,
                self.verifier.to_bytes(),
                self.genesis.to_bytes(),
                &self.rotations,
            ))
        }
        .map_err(|_| Reason::Invalid)?;
        let mut bytes = Zeroizing::new(Vec::with_capacity(144 + metadata.len()));
        bytes.extend_from_slice(VAULT);
        bytes.push(
            (u8::from(signer.is_some()) * WRITER)
                | (u8::from(self.legacy.is_some() && signer.is_some()) * LEGACY),
        );
        bytes.extend_from_slice(signer.map_or(&[0; 32], |s| s.as_bytes()));
        bytes.extend_from_slice(self.key.as_ref());
        if writer {
            bytes.extend_from_slice(self.local.as_ref());
        } else {
            bytes.extend_from_slice(&random::<32>());
        }
        if let Some(old) = self.legacy.as_ref().filter(|_| signer.is_some()) {
            bytes.extend_from_slice(old.as_ref());
        }
        bytes.extend(metadata);
        Ok(bytes)
    }

    pub fn vault_record(&self) -> Result<Zeroizing<Vec<u8>>, Reason> {
        self.record(true)
    }

    pub fn reader_record(&self) -> Result<Zeroizing<Vec<u8>>, Reason> {
        self.record(false)
    }

    pub fn from_vault(pin: Pin, bytes: &[u8]) -> Result<Self, Reason> {
        let custody = match bytes.strip_prefix(VAULT.as_slice()) {
            Some(rest) => Self::current(rest)?,
            None => Self::legacy_record(bytes)?,
        };
        if custody.workspace != pin.workspace
            || custody.genesis != pin.signer
            || pin.signer_at(&custody.rotations, custody.epoch).ok() != Some(custody.verifier)
            || custody
                .signer
                .as_ref()
                .is_some_and(|s| s.verifying_key() != custody.verifier)
            || custody.epoch == 0
            || custody.devices.len() > 256
            || custody.devices.contains(&custody.recovery)
            || !custody.writers.is_subset(&custody.devices)
        {
            return Err(Reason::Denied);
        }
        Ok(custody)
    }

    fn current(mut rest: &[u8]) -> Result<Self, Reason> {
        let [flags] = take::<1>(&mut rest)?;
        let signer: [u8; 32] = take(&mut rest)?;
        let key: [u8; 32] = take(&mut rest)?;
        let local: [u8; 32] = take(&mut rest)?;
        let legacy = if flags & LEGACY != 0 {
            Some(Zeroizing::new(take::<32>(&mut rest)?))
        } else {
            None
        };
        let (workspace, epoch, recovery, devices, writers, verifier, genesis, rotations) =
            metadata(rest)?;
        Ok(Self {
            workspace,
            epoch,
            recovery,
            devices,
            writers,
            rotations,
            genesis: VerifyingKey::from_bytes(&genesis).map_err(|_| Reason::Corrupt)?,
            verifier: VerifyingKey::from_bytes(&verifier).map_err(|_| Reason::Corrupt)?,
            signer: (flags & WRITER != 0).then(|| SigningKey::from_bytes(&signer)),
            key: Zeroizing::new(key),
            local: Zeroizing::new(local),
            legacy,
        })
    }

    fn legacy_record(bytes: &[u8]) -> Result<Self, Reason> {
        let (keys, metadata) = bytes.split_at_checked(64).ok_or(Reason::Locked)?;
        let (workspace, epoch, recovery, devices): (Id, u64, Recipient, BTreeSet<Recipient>) =
            serde_json::from_slice(metadata).map_err(|_| Reason::Corrupt)?;
        let signer = SigningKey::from_bytes(keys[..32].try_into().map_err(|_| Reason::Locked)?);
        Ok(Self {
            workspace,
            epoch,
            recovery,
            devices,
            writers: BTreeSet::new(),
            genesis: signer.verifying_key(),
            verifier: signer.verifying_key(),
            rotations: Vec::new(),
            legacy: Some(Zeroizing::new(legacy_key(&signer))),
            signer: Some(signer),
            key: Zeroizing::new(keys[32..].try_into().map_err(|_| Reason::Locked)?),
            local: Zeroizing::new(random()),
        })
    }

    #[must_use]
    pub fn migrating(&self) -> bool {
        self.legacy.is_some()
    }

    pub fn retire_legacy(&mut self) {
        self.legacy = None;
    }

    fn local_cipher(&self) -> Result<XChaCha20Poly1305, Reason> {
        let mut okm = Zeroizing::new([0_u8; 32]);
        let mut info = b"orbist-sync-local-key-v2".to_vec();
        info.extend(self.workspace.0.to_be_bytes());
        Hkdf::<Sha256>::new(Some(VAULT.as_slice()), self.local.as_ref())
            .expand(&info, okm.as_mut_slice())
            .map_err(|_| Reason::Corrupt)?;
        Ok(XChaCha20Poly1305::new((&*okm).into()))
    }

    #[must_use]
    pub fn derive(&self, purpose: &str) -> Zeroizing<[u8; 32]> {
        let mut okm = Zeroizing::new([0_u8; 32]);
        let mut info = b"orbist-derived-key-v2:".to_vec();
        info.extend(purpose.as_bytes());
        if Hkdf::<Sha256>::new(Some(VAULT.as_slice()), self.local.as_ref())
            .expand(&info, okm.as_mut_slice())
            .is_err()
        {
            okm.fill(0);
        }
        okm
    }

    pub fn protect_local(&self, bytes: &[u8]) -> Result<Vec<u8>, Reason> {
        let nonce: [u8; 24] = random();
        let mut record = nonce.to_vec();
        record.extend(
            self.local_cipher()?
                .encrypt(
                    (&nonce).into(),
                    Payload {
                        msg: bytes,
                        aad: LOCAL_AAD,
                    },
                )
                .map_err(|_| Reason::Corrupt)?,
        );
        Ok(record)
    }

    pub fn read_local(&self, record: &[u8]) -> Result<Zeroizing<Vec<u8>>, Reason> {
        self.open_local(record).map(|(plain, _)| plain)
    }

    pub fn open_local(&self, record: &[u8]) -> Result<(Zeroizing<Vec<u8>>, bool), Reason> {
        let (nonce, msg) = record.split_at_checked(24).ok_or(Reason::Corrupt)?;
        let current = self.local_cipher()?.decrypt(
            nonce.into(),
            Payload {
                msg,
                aad: LOCAL_AAD,
            },
        );
        if let Ok(plain) = current {
            return Ok((Zeroizing::new(plain), false));
        }
        let old = self.legacy.as_ref().ok_or(Reason::Corrupt)?;
        XChaCha20Poly1305::new((&**old).into())
            .decrypt(
                nonce.into(),
                Payload {
                    msg,
                    aad: LEGACY_AAD,
                },
            )
            .map(|plain| (Zeroizing::new(plain), true))
            .map_err(|_| Reason::Corrupt)
    }
}

fn legacy_key(signer: &SigningKey) -> [u8; 32] {
    Sha256::new()
        .chain_update(LEGACY_LABEL)
        .chain_update(signer.as_bytes())
        .finalize()
        .into()
}

#[cfg(any(test, feature = "legacy-fixtures"))]
impl Custody {
    pub fn legacy_protect_local(&self, bytes: &[u8]) -> Result<Vec<u8>, Reason> {
        let signer = self.signer.as_ref().ok_or(Reason::Denied)?;
        let nonce: [u8; 24] = random();
        let mut record = nonce.to_vec();
        record.extend(
            XChaCha20Poly1305::new((&legacy_key(signer)).into())
                .encrypt(
                    (&nonce).into(),
                    Payload {
                        msg: bytes,
                        aad: LEGACY_AAD,
                    },
                )
                .map_err(|_| Reason::Corrupt)?,
        );
        Ok(record)
    }

    pub fn legacy_vault_record(&self) -> Result<Zeroizing<Vec<u8>>, Reason> {
        let signer = self.signer.as_ref().ok_or(Reason::Denied)?;
        let metadata =
            serde_json::to_vec(&(self.workspace, self.epoch, self.recovery, &self.devices))
                .map_err(|_| Reason::Invalid)?;
        let mut bytes = Zeroizing::new(Vec::new());
        bytes.extend_from_slice(signer.as_bytes());
        bytes.extend_from_slice(self.key.as_ref());
        bytes.extend(metadata);
        Ok(bytes)
    }
}
