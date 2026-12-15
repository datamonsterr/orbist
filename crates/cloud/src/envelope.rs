use crate::{Id, Reason, check};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, OsRng, Payload, rand_core::RngCore},
};
use crypto_box::{PublicKey, SecretKey};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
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
    signer: SigningKey,
    epoch: u64,
    recovery: Recipient,
    devices: BTreeSet<Recipient>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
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

#[derive(Serialize, Deserialize)]
struct Header {
    workspace: Id,
    epoch: u64,
    revision: u64,
    parent: u64,
    nonce: [u8; 24],
    wrappers: Vec<([u8; 32], Vec<u8>)>,
}

impl Custody {
    #[must_use]
    pub fn new(workspace: Id, recovery: Recipient) -> Self {
        Self {
            workspace,
            recovery,
            key: Zeroizing::new(random()),
            signer: SigningKey::from_bytes(&Zeroizing::new(random())),
            epoch: 1,
            devices: BTreeSet::new(),
        }
    }
    #[must_use]
    pub fn pin(&self) -> Pin {
        Pin {
            workspace: self.workspace,
            signer: self.signer.verifying_key(),
        }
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
        if !self.devices.remove(&device) {
            return Err(Reason::Denied);
        }
        self.rotate();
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
        out.extend(self.signer.sign(&out).to_bytes());
        check(&out)?;
        Ok(out)
    }
}

impl Pin {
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
        self.signer
            .verify_strict(
                body,
                &Signature::from_slice(sig).map_err(|_| Reason::Corrupt)?,
            )
            .map_err(|_| Reason::Corrupt)?;
        let h: Header = serde_json::from_slice(&body[5..5 + size]).map_err(|_| Reason::Corrupt)?;
        if h.workspace != self.workspace
            || h.parent.checked_add(1) != Some(h.revision)
            || h.epoch == 0
        {
            return Err(Reason::Stale);
        }
        Ok((h, 5 + size))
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
impl HighWater {
    pub fn open(path: &Path) -> Result<Self, Reason> {
        let db = Connection::open(path)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS marks(workspace INTEGER PRIMARY KEY,revision INTEGER,epoch INTEGER,digest BLOB)")?;
        Ok(Self(db))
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
        let mark = tx
            .query_row(
                "SELECT revision,epoch,digest FROM marks WHERE workspace=?",
                [h.workspace.0],
                |row| {
                    Ok((
                        row.get::<_, u64>(0)?,
                        row.get::<_, u64>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                    ))
                },
            )
            .optional()?;
        if let Some((rev, epoch, previous)) = mark
            && (h.epoch < epoch
                || (h.parent != rev && (rev != h.revision || previous != digest.as_slice())))
        {
            return Err(Reason::Stale);
        }
        let data = pin.open(proof, h.revision, bytes)?;
        tx.execute(
            "INSERT OR REPLACE INTO marks VALUES(?,?,?,?)",
            params![h.workspace.0, h.revision, h.epoch, digest.as_slice()],
        )?;
        tx.commit()?;
        Ok(data)
    }
}

impl Custody {
    pub fn verify_pending(&self, revision: u64, bytes: &[u8]) -> Result<(), Reason> {
        let (header, _) = self.pin().verify(bytes)?;
        if header.epoch != self.epoch || header.revision != revision {
            return Err(Reason::Stale);
        }
        Ok(())
    }
}

impl Custody {
    pub fn vault_record(&self) -> Result<Zeroizing<Vec<u8>>, Reason> {
        let metadata =
            serde_json::to_vec(&(self.workspace, self.epoch, self.recovery, &self.devices))
                .map_err(|_| Reason::Invalid)?;
        let mut bytes = Zeroizing::new(Vec::with_capacity(64 + metadata.len()));
        bytes.extend_from_slice(self.signer.as_bytes());
        bytes.extend_from_slice(self.key.as_ref());
        bytes.extend(metadata);
        Ok(bytes)
    }

    pub fn from_vault(pin: Pin, bytes: &[u8]) -> Result<Self, Reason> {
        let (keys, metadata) = bytes.split_at_checked(64).ok_or(Reason::Locked)?;
        let (workspace, epoch, recovery, devices): (Id, u64, Recipient, BTreeSet<Recipient>) =
            serde_json::from_slice(metadata).map_err(|_| Reason::Corrupt)?;
        let signer = SigningKey::from_bytes(keys[..32].try_into().map_err(|_| Reason::Locked)?);
        if workspace != pin.workspace
            || signer.verifying_key() != pin.signer
            || epoch == 0
            || devices.len() > 256
            || devices.contains(&recovery)
        {
            return Err(Reason::Denied);
        }
        Ok(Self {
            workspace,
            epoch,
            recovery,
            devices,
            signer,
            key: Zeroizing::new(keys[32..].try_into().map_err(|_| Reason::Locked)?),
        })
    }

    fn local_cipher(&self) -> XChaCha20Poly1305 {
        let key = Sha256::new()
            .chain_update(b"orbist-sync-local-key-v1")
            .chain_update(self.signer.as_bytes())
            .finalize();
        XChaCha20Poly1305::new((&key[..]).into())
    }
    pub fn protect_local(&self, bytes: &[u8]) -> Result<Vec<u8>, Reason> {
        let nonce: [u8; 24] = random();
        let mut record = nonce.to_vec();
        record.extend(
            self.local_cipher()
                .encrypt(
                    (&nonce).into(),
                    Payload {
                        msg: bytes,
                        aad: b"orbist-sync-state-v1",
                    },
                )
                .map_err(|_| Reason::Corrupt)?,
        );
        Ok(record)
    }

    pub fn read_local(&self, record: &[u8]) -> Result<Zeroizing<Vec<u8>>, Reason> {
        let (nonce, msg) = record.split_at_checked(24).ok_or(Reason::Corrupt)?;
        self.local_cipher()
            .decrypt(
                nonce.into(),
                Payload {
                    msg,
                    aad: b"orbist-sync-state-v1",
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| Reason::Corrupt)
    }
}
