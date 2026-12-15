use anyhow::{Context, Result, anyhow, ensure};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Ask(String),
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
    actions: Vec<Entry>,
}

pub struct Outbox {
    directory: File,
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
        let directory = File::open(dir)?;
        directory.try_lock().context("outbox already open")?;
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
            directory,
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
        let mut file =
            tempfile::NamedTempFile::new_in(self.path.parent().context("missing directory")?)?;
        file.write_all(&nonce)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(&self.path)?;
        self.data = next;
        self.directory.sync_all()?;
        Ok(())
    }

    pub fn cache(&mut self, history: Vec<String>) -> Result<()> {
        self.commit(Cache {
            history,
            actions: self.data.actions.clone(),
        })
    }

    #[must_use]
    pub fn history(&self) -> &[String] {
        &self.data.history
    }

    pub fn queue(&mut self, id: &str, action: Action) -> Result<()> {
        ensure!(valid_id(id), "invalid request id");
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
