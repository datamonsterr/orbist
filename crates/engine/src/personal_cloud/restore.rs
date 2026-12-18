use orbist_cloud::{HighWater, Id, Pin, PrivateKey, Reason, Recipient};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Clone)]
pub struct Confirmed {
    revision: u64,
    time: u64,
    bytes: Vec<u8>,
}

impl Confirmed {
    #[must_use]
    pub fn revision(&self) -> u64 {
        orbist_trace::skip!("Pure read of verified copy revision");
        self.revision
    }

    #[must_use]
    pub fn confirmed_at(&self) -> u64 {
        orbist_trace::skip!("Pure read of verified copy timestamp");
        self.time
    }

    pub fn verified(
        pin: Pin,
        proof: &PrivateKey,
        revision: u64,
        confirmed_at: u64,
        bytes: &[u8],
    ) -> Result<Self, Reason> {
        pin.open(proof, revision, bytes)?;
        Ok(Self {
            revision,
            time: confirmed_at,
            bytes: bytes.to_vec(),
        })
    }
}

pub struct Preview {
    pub id: [u8; 32],
    pub workspace: Id,
    pub revision: u64,
    pub confirmed_at: u64,
    pub destination: PathBuf,
    pub local_bytes_at_risk: usize,
}

struct Staged {
    id: [u8; 32],
    copy: Confirmed,
    expires: u64,
    proof: Recipient,
    local: Option<[u8; 32]>,
    file: NamedTempFile,
}

pub struct Recovery {
    destination: PathBuf,
    pin: Pin,
    marks: Option<HighWater>,
    staged: Option<Staged>,
}

fn read(path: &Path) -> Result<Option<Vec<u8>>, Reason> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => fs::read(path).map(Some).map_err(|_| Reason::Unavailable),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(Reason::Denied),
    }
}

pub(super) fn staged_file(path: &Path, data: &[u8]) -> Result<NamedTempFile, Reason> {
    let mut staged = NamedTempFile::new_in(path.parent().ok_or(Reason::Invalid)?)
        .map_err(|_| Reason::Unavailable)?;
    staged
        .write_all(data)
        .and_then(|()| staged.as_file().sync_all())
        .map_err(|_| Reason::Unavailable)?;
    Ok(staged)
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

impl Recovery {
    #[must_use]
    pub fn new(destination: PathBuf, pin: Pin) -> Self {
        Self {
            destination,
            pin,
            marks: None,
            staged: None,
        }
    }
    #[must_use]
    pub fn with_marks(destination: PathBuf, pin: Pin, marks: HighWater) -> Self {
        Self {
            marks: Some(marks),
            ..Self::new(destination, pin)
        }
    }
    pub fn cancel(&mut self) {
        self.staged = None;
    }
    #[must_use]
    pub fn rollback_path(&self) -> PathBuf {
        let mut name = self.destination.as_os_str().to_owned();
        name.push(".orbist-rollback");
        PathBuf::from(name)
    }
    pub fn preview_restore(
        &mut self,
        copy: &Confirmed,
        proof: &PrivateKey,
        now: u64,
    ) -> Result<Preview, Reason> {
        self.cancel();
        if let Some(marks) = &self.marks {
            marks.check(self.pin, &copy.bytes)?;
        }
        let data = self.pin.open(proof, copy.revision, &copy.bytes)?;
        let file = staged_file(&self.destination, &data)?;
        let local = read(&self.destination)?;
        let mut id = [0; 32];
        aws_lc_rs::rand::fill(&mut id).map_err(|_| Reason::Unavailable)?;
        self.staged = Some(Staged {
            id,
            copy: copy.clone(),
            expires: now.saturating_add(300),
            proof: proof.public(),
            local: local.as_deref().map(digest),
            file,
        });
        Ok(Preview {
            id,
            workspace: self.pin.workspace,
            revision: copy.revision,
            confirmed_at: copy.time,
            destination: self.destination.clone(),
            local_bytes_at_risk: local.map_or(0, |b| b.len()),
        })
    }
    pub fn confirm_restore(
        &mut self,
        id: [u8; 32],
        proof: &PrivateKey,
        now: u64,
    ) -> Result<u64, Reason> {
        let stage = self.staged.take().ok_or(Reason::Stale)?;
        if id != stage.id || stage.proof != proof.public() || stage.expires <= now {
            return Err(Reason::Denied);
        }
        let data = match self.marks.as_mut() {
            Some(marks) => marks.restore(self.pin, proof, &stage.copy.bytes)?,
            None => self
                .pin
                .open(proof, stage.copy.revision, &stage.copy.bytes)?,
        };
        if read(stage.file.path())?.as_deref() != Some(data.as_slice()) {
            return Err(Reason::Corrupt);
        }
        let local = read(&self.destination)?;
        if local.as_deref().map(digest) != stage.local {
            return Err(Reason::Stale);
        }
        if let Some(old) = local {
            let rollback = self.rollback_path();
            staged_file(&rollback, &old)?
                .persist(&rollback)
                .map_err(|_| Reason::Unavailable)?;
            if read(&self.destination)?.as_deref().map(digest) != stage.local {
                return Err(Reason::Stale);
            }
            stage
                .file
                .persist(&self.destination)
                .map_err(|_| Reason::Unavailable)?;
        } else {
            stage
                .file
                .persist_noclobber(&self.destination)
                .map_err(|_| Reason::Conflict)?;
        }
        Ok(stage.copy.revision)
    }
}
