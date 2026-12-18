use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

pub(crate) fn token() -> Result<String> {
    let mut bytes = [0; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow!("random source unavailable"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Ask(String),
    Revoke(String),
    Wake(String),
    NotifyOnReturn(String),
    Schedule {
        id: String,
        revision: u64,
        value: String,
    },
    Decision {
        id: String,
        revision: u64,
        reply: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Pending,
    Applied,
    Refused(Refusal),
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    id: String,
    action: Action,
    status: Status,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Cache {
    history: Vec<String>,
    epoch: u64,
    actions: Vec<Entry>,
}

pub struct Outbox {
    workspace: String,
    device: String,
    _lock: File,
    path: PathBuf,
    binding: Vec<u8>,
    key: LessSafeKey,
    data: Cache,
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 128 && !id.contains(char::is_control)
}

impl Outbox {
    pub fn open(dir: &Path, workspace: &str, device: &str, key: &[u8; 32]) -> Result<Self> {
        ensure!(valid_id(workspace) && valid_id(device), "invalid identity");
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("outbox.lock"))?;
        lock.try_lock().context("outbox already open")?;
        let path = dir.join("outbox.bin");
        let binding = serde_json::to_vec(&("orbist-outbox-v1", workspace, device))?;
        let key = LessSafeKey::new(
            UnboundKey::new(&AES_256_GCM, key).map_err(|_| anyhow!("invalid key"))?,
        );
        let data = match path.symlink_metadata() {
            Ok(meta) => {
                ensure!(meta.is_file(), "invalid outbox path");
                let mut bytes = fs::read(&path)?;
                let (nonce, ciphertext) =
                    bytes.split_at_mut_checked(12).context("truncated outbox")?;
                let nonce = Nonce::try_assume_unique_for_key(nonce)
                    .map_err(|_| anyhow!("invalid nonce"))?;
                let plaintext = key
                    .open_in_place(nonce, Aad::from(&binding), ciphertext)
                    .map_err(|_| anyhow!("outbox authentication failed"))?;
                serde_json::from_slice(plaintext)?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Cache::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            workspace: workspace.into(),
            device: device.into(),
            _lock: lock,
            path,
            binding,
            key,
            data,
        })
    }

    fn commit(&mut self, next: Cache) -> Result<()> {
        let mut bytes = serde_json::to_vec(&next)?;
        let mut nonce = [0; 12];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| anyhow!("random source unavailable"))?;
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(&self.binding),
                &mut bytes,
            )
            .map_err(|_| anyhow!("outbox encryption failed"))?;
        let directory = self.path.parent().context("missing directory")?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(&nonce)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(&self.path)?;
        self.data = next;
        #[cfg(unix)]
        File::open(directory)?.sync_all()?;
        Ok(())
    }

    pub fn cache(&mut self, history: Vec<String>) -> Result<()> {
        self.commit(Cache {
            history,
            epoch: self.data.epoch,
            actions: self.data.actions.clone(),
        })
    }

    #[must_use]
    pub fn history(&self) -> &[String] {
        &self.data.history
    }

    pub fn queue(&mut self, id: &str, action: Action) -> Result<()> {
        ensure!(valid_id(id), "invalid request id");
        ensure!(action.valid(), "invalid action");
        if let Some(old) = self.data.actions.iter().find(|entry| entry.id == id) {
            ensure!(old.action == action, "changed submission");
            return Ok(());
        }
        let mut next = self.data.clone();
        next.actions.push(Entry {
            id: id.into(),
            action,
            status: Status::Pending,
        });
        self.commit(next)
    }

    #[must_use]
    pub fn status(&self, id: &str) -> Option<Status> {
        self.data
            .actions
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.status)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    Expired,
    Superseded,
    Unauthorized,
    Changed,
    WakeUnavailable,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Grants {
    pub read_only: bool,
    pub manage_devices: bool,
    pub approve_role: Option<String>,
    #[serde(default)]
    pub approve_any: bool,
}

impl Action {
    fn valid(&self) -> bool {
        orbist_trace::skip!("Checks private offline actions before queue and replay");
        let text = |s: &str| !s.trim().is_empty() && s.len() <= 16384;
        match self {
            Self::Revoke(id) | Self::Wake(id) | Self::NotifyOnReturn(id) => valid_id(id),
            Self::Ask(message) => !message.trim().is_empty() && crate::fits_composer(message),
            Self::Schedule { id, value, .. } => valid_id(id) && text(value),
            Self::Decision { id, reply, .. } => valid_id(id) && text(reply),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Authority {
    workspace: String,
    epoch: u64,
    members: BTreeMap<String, Grants>,
    revoked: BTreeSet<String>,
    wake: BTreeSet<String>,
    alerts: BTreeMap<String, BTreeSet<String>>,
    challenges: BTreeMap<String, Challenge>,
    decisions: BTreeMap<String, (u64, u64)>,
    schedules: BTreeMap<String, (u64, String)>,
    receipts: Vec<(String, Entry)>,
}

impl Authority {
    pub fn new(workspace: &str, epoch: u64) -> Result<Self> {
        ensure!(valid_id(workspace), "invalid workspace");
        Ok(Self {
            workspace: workspace.into(),
            epoch,
            members: BTreeMap::new(),
            revoked: BTreeSet::new(),
            wake: BTreeSet::new(),
            alerts: BTreeMap::new(),
            challenges: BTreeMap::new(),
            decisions: BTreeMap::new(),
            schedules: BTreeMap::new(),
            receipts: Vec::new(),
        })
    }

    #[must_use]
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn promote(&mut self, epoch: u64) -> Result<()> {
        ensure!(epoch > self.epoch, "stale authority");
        self.epoch = epoch;
        Ok(())
    }

    pub fn enroll(&mut self, device: &str, grants: Grants) -> Result<()> {
        ensure!(
            valid_id(device)
                && !self.members.contains_key(device)
                && !self.revoked.contains(device),
            "invalid enrollment"
        );
        self.members.insert(device.into(), grants);
        Ok(())
    }

    pub fn schedule(&mut self, id: &str, revision: u64, value: &str) -> Result<()> {
        ensure!(
            valid_id(id)
                && self
                    .schedules
                    .get(id)
                    .is_none_or(|(old, _)| revision > *old),
            "invalid schedule revision"
        );
        self.schedules.insert(id.into(), (revision, value.into()));
        Ok(())
    }

    #[must_use]
    pub fn schedule_value(&self, id: &str) -> Option<&str> {
        self.schedules.get(id).map(|(_, value)| value.as_str())
    }

    pub fn decision(&mut self, id: &str, revision: u64, expires: u64) -> Result<()> {
        ensure!(
            valid_id(id)
                && self
                    .decisions
                    .get(id)
                    .is_none_or(|(old, _)| revision > *old),
            "invalid decision revision"
        );
        self.decisions.insert(id.into(), (revision, expires));
        Ok(())
    }

    pub fn applied(&self) -> impl Iterator<Item = (&str, &Action)> {
        self.receipts
            .iter()
            .filter(|(_, e)| e.status == Status::Applied)
            .map(|(device, e)| (device.as_str(), &e.action))
    }

    pub fn replay(
        &mut self,
        phones: &mut [&mut Outbox],
        epoch: u64,
        now: u64,
        persist: impl FnOnce(&Self) -> Result<()>,
    ) -> Result<()> {
        ensure!(self.epoch == epoch, "stale authority");
        let mut next = self.clone();
        let mut updates = Vec::new();
        for phone in phones.iter() {
            ensure!(
                phone.workspace == self.workspace && phone.data.epoch <= epoch,
                "wrong workspace or stale authority"
            );
            let mut data = phone.data.clone();
            data.epoch = epoch;
            updates.push(data);
        }
        for revoking in [true, false] {
            for (phone, data) in phones.iter().zip(&mut updates) {
                for entry in &mut data.actions {
                    if entry.status == Status::Pending
                        && matches!(entry.action, Action::Revoke(_)) == revoking
                    {
                        next.receive(&phone.device, entry, now);
                    }
                }
            }
        }
        persist(&next)?;
        *self = next;
        for (phone, data) in phones.iter_mut().zip(updates) {
            phone.commit(data)?;
        }
        Ok(())
    }

    fn receive(&mut self, device: &str, entry: &mut Entry, now: u64) {
        if self.members.get(device).is_none_or(|grant| grant.read_only) {
            entry.status = Status::Refused(Refusal::Unauthorized);
            return;
        }
        if let Some((_, old)) = self
            .receipts
            .iter()
            .find(|(owner, e)| owner == device && e.id == entry.id)
        {
            entry.status = if old.action == entry.action {
                old.status
            } else {
                Status::Refused(Refusal::Changed)
            };
            return;
        }
        entry.status = match self.apply(device, &entry.action, now) {
            Ok(()) => Status::Applied,
            Err(reason) => Status::Refused(reason),
        };
        self.receipts.push((device.into(), entry.clone()));
    }

    fn apply(&mut self, device: &str, action: &Action, now: u64) -> Result<(), Refusal> {
        match action {
            Action::Ask(_) => (),
            Action::Revoke(target) => {
                if !self.members[device].manage_devices || !self.members.contains_key(target) {
                    return Err(Refusal::Unauthorized);
                }
                self.revoke(target);
            }
            Action::Wake(host) => {
                if !self.members[device].manage_devices {
                    return Err(Refusal::Unauthorized);
                }
                if !self.wake.contains(host) {
                    return Err(Refusal::WakeUnavailable);
                }
            }
            Action::NotifyOnReturn(host) => {
                self.alerts
                    .entry(host.clone())
                    .or_default()
                    .insert(device.into());
            }
            Action::Schedule {
                id,
                revision,
                value,
            } => {
                let (current, text) = self.schedules.get_mut(id).ok_or(Refusal::Superseded)?;
                if current != revision {
                    return Err(Refusal::Superseded);
                }
                *current = current.checked_add(1).ok_or(Refusal::Superseded)?;
                text.clone_from(value);
            }
            Action::Decision { id, revision, .. } => {
                let (current, expires) = self.decisions.get_mut(id).ok_or(Refusal::Superseded)?;
                if current != revision || *expires == 0 {
                    return Err(Refusal::Superseded);
                }
                if now >= *expires {
                    return Err(Refusal::Expired);
                }
                *expires = 0;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Challenge {
    nonce: String,
    pub public_key: String,
    pub workspace: String,
    pub target: String,
    pub role: String,
    pub expires: u64,
}

impl Authority {
    pub fn revoke(&mut self, device: &str) {
        self.members.remove(device);
        self.revoked.insert(device.into());
        for subscribers in self.alerts.values_mut() {
            subscribers.remove(device);
        }
    }

    pub fn set_wake_supported(&mut self, host: &str, supported: bool) -> Result<()> {
        ensure!(valid_id(host), "invalid host");
        if supported {
            self.wake.insert(host.into());
        } else {
            self.wake.remove(host);
        }
        Ok(())
    }

    pub fn return_alerts(&mut self, host: &str) -> Vec<String> {
        self.alerts
            .remove(host)
            .unwrap_or_default()
            .into_iter()
            .collect()
    }

    pub fn challenge(
        &mut self,
        public_key: &str,
        role: &str,
        target: &str,
        expires: u64,
    ) -> Result<Challenge> {
        ensure!(
            valid_id(public_key) && valid_id(role) && valid_id(target),
            "invalid device challenge"
        );
        let request = Challenge {
            nonce: token()?,
            public_key: public_key.into(),
            workspace: self.workspace.clone(),
            target: target.into(),
            role: role.into(),
            expires,
        };
        self.challenges
            .insert(request.nonce.clone(), request.clone());
        Ok(request)
    }

    pub fn approve(
        &mut self,
        device: &str,
        request: &Challenge,
        confirmed: bool,
        now: u64,
    ) -> Result<()> {
        let grants = self.members.get(device).context("unknown device")?;
        ensure!(
            confirmed
                && !grants.read_only
                && (grants.approve_any || grants.approve_role.as_ref() == Some(&request.role)),
            "device approval unavailable"
        );
        ensure!(
            self.challenges.get(&request.nonce) == Some(request),
            "changed or spent challenge"
        );
        ensure!(now < request.expires, "expired challenge");
        self.challenges.remove(&request.nonce);
        Ok(())
    }
}

impl Authority {
    pub fn approve_with<T>(
        &mut self,
        device: &str,
        request: &Challenge,
        confirmed: bool,
        now: u64,
        wrap: impl FnOnce(&Challenge) -> Result<T>,
    ) -> Result<T> {
        let mut next = self.clone();
        next.approve(device, request, confirmed, now)?;
        let wrapped = wrap(request)?;
        *self = next;
        Ok(wrapped)
    }

    pub fn set_grants(&mut self, device: &str, grants: Grants) -> Result<()> {
        *self.members.get_mut(device).context("unknown device")? = grants;
        Ok(())
    }

    pub fn pending(&self) -> impl Iterator<Item = &Challenge> {
        self.challenges.values()
    }

    pub(crate) fn enrolled(&self, device: &str) -> bool {
        self.members.contains_key(device)
    }
}
