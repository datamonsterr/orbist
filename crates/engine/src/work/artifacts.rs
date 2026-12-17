use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    num::NonZeroUsize,
    path::{Component, Path, PathBuf},
};

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{NodeKey, PeerIdentity, Refusal, Timestamp};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use super::spec::content_digest;
use crate::journal;

#[derive(Debug, thiserror::Error)]
pub enum ArtifactError {
    #[error("no artifact was shared for this task")]
    Missing,
    #[error("integrity")]
    Integrity,
    #[error("outside the workspace")]
    Escaped,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    File,
    Proof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Backend {
    Local {
        peer: NodeKey,
    },
    #[serde(other)]
    Unknown,
}

impl Default for Backend {
    fn default() -> Self {
        orbist_trace::skip!("Legacy records have no recorded owner");
        Self::Local {
            peer: NodeKey(String::new()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Shared {
    root: PathBuf,
    pub name: String,
    pub digest: String,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub backend: Backend,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub expires_at: Option<Timestamp>,
}

#[derive(Clone, Copy)]
pub enum Artifact<'a> {
    Legacy,
    File(&'a str),
    Proof(&'a str),
}

impl Artifact<'_> {
    fn key(self, task: &TaskId) -> Result<String, ArtifactError> {
        orbist_trace::skip!("Internal journal key validation only");
        let (kind, id) = match self {
            Self::Legacy => return Ok(format!("artifact/{}", task.0)),
            Self::File(id) => ("file", id),
            Self::Proof(id) => ("proof", id),
        };
        if task.0.contains('/') || id.is_empty() || id.contains('/') {
            return Err(ArtifactError::Escaped);
        }
        Ok(format!("artifact/{}/{kind}/{id}", task.0))
    }
}

#[cfg(unix)]
fn open_beneath(root: &Path, relative: &Path) -> io::Result<File> {
    use rustix::fs::{CWD, Mode, OFlags, openat};

    let file = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let directory = file | OFlags::DIRECTORY;
    let mut handle = openat(CWD, root, directory, Mode::empty())?;
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        let flags = if parts.peek().is_some() {
            directory
        } else {
            file
        };
        handle = openat(&handle, part.as_os_str(), flags, Mode::empty())?;
    }
    Ok(File::from(handle))
}

#[cfg(not(unix))]
fn open_beneath(root: &Path, relative: &Path) -> io::Result<File> {
    let target = root.join(relative);
    let file = File::open(&target)?;
    if target.canonicalize()? == target {
        Ok(file)
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

fn confined(root: &Path, name: &str) -> Result<File, ArtifactError> {
    orbist_trace::skip!("Workspace paths are private");
    let root = root.canonicalize()?;
    let target = root.join(name).canonicalize()?;
    let relative = target
        .strip_prefix(&root)
        .map_err(|_| ArtifactError::Escaped)?;
    Ok(open_beneath(&root, relative)?)
}

pub fn read_confined(root: &Path, name: &str) -> Result<Vec<u8>, ArtifactError> {
    orbist_trace::skip!("Compatibility buffer for local workspace reads");
    let mut content = Vec::new();
    io::copy(&mut confined(root, name)?, &mut content)?;
    Ok(content)
}

fn transfer(mut input: impl Read, mut output: impl Write, hash: &mut Sha256) -> io::Result<u64> {
    orbist_trace::skip!("Chunk bytes are private and callers record completion");
    let mut buffer = [0; 16384];
    let mut size = 0;
    loop {
        let count = match input.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if count == 0 {
            return Ok(size);
        }
        output.write_all(&buffer[..count])?;
        hash.update(&buffer[..count]);
        size += count as u64;
    }
}

pub fn share_artifact(
    home: &mut Coordinator,
    task: &TaskId,
    root: &Path,
    name: &str,
) -> Result<(), ArtifactError> {
    orbist_trace::skip!("The shared artifact commit records publication");
    share(home, task, Artifact::Legacy, root, name, None, false)
}

pub fn share(
    home: &mut Coordinator,
    task: &TaskId,
    artifact: Artifact<'_>,
    root: &Path,
    name: &str,
    storage: Option<&Path>,
    pinned: bool,
) -> Result<(), ArtifactError> {
    let key = artifact.key(task)?;
    let mut hash = Sha256::new();
    let input = confined(root, name)?;
    let (kind, root, size) = if matches!(artifact, Artifact::Proof(_)) {
        let storage = storage.ok_or(ArtifactError::Missing)?.canonicalize()?;
        if journal::get::<Shared>(home, &key)?.is_some() {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists).into());
        }
        let mut file = NamedTempFile::new_in(&storage)?;
        let size = transfer(input, &mut file, &mut hash)?;
        file.as_file().sync_all()?;
        file.persist(storage.join(content_digest(key.as_bytes())))
            .map_err(|failed| failed.error)?;
        (Kind::Proof, storage, size)
    } else {
        (
            Kind::File,
            root.to_owned(),
            transfer(input, io::sink(), &mut hash)?,
        )
    };
    let shared = Shared {
        root,
        name: name.to_owned(),
        digest: orbist_fleet::hex(&hash.finalize()),
        size,
        kind,
        backend: Backend::Local {
            peer: home.identity().node_key.clone(),
        },
        pinned,
        expires_at: None,
    };
    home.commit_with(None, &[journal::put(key, &shared)?])?;
    orbist_trace::event!("artifact.shared", "size": size, "proof": kind == Kind::Proof);
    Ok(())
}

pub fn metadata(
    home: &Coordinator,
    task: &TaskId,
    artifact: Artifact<'_>,
) -> Result<Shared, ArtifactError> {
    orbist_trace::skip!("Read-only artifact lookup without paths in traces");
    let mut shared: Shared =
        journal::get(home, &artifact.key(task)?)?.ok_or(ArtifactError::Missing)?;
    if shared.backend == Backend::default() {
        shared.backend = Backend::Local {
            peer: home.identity().node_key.clone(),
        };
    }
    Ok(shared)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    pub digest: String,
    pub chunks: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    Written,
    Already,
}

fn chunks(mut file: File, size: NonZeroUsize) -> impl Iterator<Item = io::Result<Vec<u8>>> {
    orbist_trace::skip!("Per-chunk iterator used by snapshot");
    std::iter::from_fn(move || {
        let mut chunk = Vec::new();
        match Read::by_ref(&mut file)
            .take(size.get() as u64)
            .read_to_end(&mut chunk)
        {
            Ok(0) => None,
            Ok(_) => Some(Ok(chunk)),
            Err(error) => Some(Err(error)),
        }
    })
}

pub fn snapshot(
    root: &Path,
    name: &str,
    size: NonZeroUsize,
) -> Result<(Manifest, impl Iterator<Item = io::Result<Vec<u8>>> + use<>), ArtifactError> {
    let mut hash = Sha256::new();
    let mut snapshot = tempfile::tempfile()?;
    let mut digests = Vec::new();
    for chunk in chunks(confined(root, name)?, size) {
        let chunk = chunk?;
        hash.update(&chunk);
        digests.push(content_digest(&chunk));
        snapshot.write_all(&chunk)?;
    }
    snapshot.rewind()?;
    orbist_trace::event!("artifact.snapshot", "chunks": digests.len());
    Ok((
        Manifest {
            name: name.to_owned(),
            digest: orbist_fleet::hex(&hash.finalize()),
            chunks: digests,
        },
        chunks(snapshot, size),
    ))
}

fn staged_chunk(staging: &Path, manifest: &Manifest, index: usize) -> PathBuf {
    staging.join(&manifest.digest).join(index.to_string())
}

fn persist(folder: &Path, target: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = NamedTempFile::new_in(folder)?;
    file.write_all(content)?;
    file.as_file().sync_all()?;
    file.persist(target).map_err(|failed| failed.error)?;
    Ok(())
}

pub fn stage_chunk(
    staging: &Path,
    manifest: &Manifest,
    index: usize,
    bytes: &[u8],
) -> Result<(), ArtifactError> {
    if manifest.chunks.get(index) != Some(&content_digest(bytes)) {
        return Err(ArtifactError::Integrity);
    }
    let folder = staging.join(&manifest.digest);
    fs::create_dir_all(&folder)?;
    Ok(persist(
        &folder,
        &staged_chunk(staging, manifest, index),
        bytes,
    )?)
}

pub fn install_artifact(
    staging: &Path,
    root: &Path,
    manifest: &Manifest,
) -> Result<Installed, ArtifactError> {
    let mut parts = Path::new(&manifest.name).components();
    if !matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return Err(ArtifactError::Escaped);
    }
    let target = root.join(&manifest.name);
    let mut hash = Sha256::new();
    let installed = if fs::symlink_metadata(&target).is_ok_and(|found| found.is_file()) {
        transfer(confined(root, &manifest.name)?, io::sink(), &mut hash)?;
        orbist_fleet::hex(&hash.finalize_reset()) == manifest.digest
    } else {
        false
    };
    let outcome = if installed {
        Installed::Already
    } else {
        let mut file = NamedTempFile::new_in(root)?;
        for index in 0..manifest.chunks.len() {
            transfer(
                File::open(staged_chunk(staging, manifest, index))?,
                &mut file,
                &mut hash,
            )?;
        }
        if orbist_fleet::hex(&hash.finalize()) != manifest.digest {
            return Err(ArtifactError::Integrity);
        }
        file.as_file().sync_all()?;
        file.persist(&target).map_err(|failed| failed.error)?;
        Installed::Written
    };
    orbist_trace::event!("artifact.installed", "written": outcome == Installed::Written);
    match fs::remove_dir_all(staging.join(&manifest.digest)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(outcome),
    }
}

pub fn release_artifact(
    home: &Coordinator,
    viewer: &PeerIdentity,
    task: &TaskId,
) -> Result<Vec<u8>, ArtifactError> {
    orbist_trace::skip!("Legacy buffer delegates to verified release");
    let mut content = Vec::new();
    io::copy(
        &mut release(home, viewer, task, Artifact::Legacy)?,
        &mut content,
    )?;
    Ok(content)
}

pub fn release(
    home: &Coordinator,
    viewer: &PeerIdentity,
    task: &TaskId,
    artifact: Artifact<'_>,
) -> Result<File, ArtifactError> {
    if viewer != home.identity() {
        home.confirms(viewer)?;
    }
    let shared = metadata(home, task, artifact)?;
    if !matches!(shared.backend, Backend::Local { peer } if peer == home.identity().node_key) {
        return Err(ArtifactError::Missing);
    }
    let input = match shared.kind {
        Kind::File => confined(&shared.root, &shared.name)?,
        Kind::Proof => open_beneath(
            &shared.root,
            Path::new(&content_digest(artifact.key(task)?.as_bytes())),
        )?,
    };
    let mut verified = tempfile::tempfile()?;
    let mut hash = Sha256::new();
    let size = transfer(input, &mut verified, &mut hash)?;
    let valid = orbist_fleet::hex(&hash.finalize()) == shared.digest;
    orbist_trace::event!("artifact.verified", "valid": valid, "size": size);
    if !valid {
        return Err(ArtifactError::Integrity);
    }
    verified.rewind()?;
    Ok(verified)
}

pub fn expire_proofs(
    home: &mut Coordinator,
    task: &TaskId,
    closed_at: Timestamp,
    days: u32,
) -> Result<(), ArtifactError> {
    let expiry = Timestamp(closed_at.0.saturating_add(u64::from(days) * 86_400_000));
    let mut changes = Vec::new();
    if task.0.contains('/') {
        return Err(ArtifactError::Escaped);
    }
    let prefix = format!("artifact/{}/proof/", task.0);
    for (key, mut shared) in journal::entries::<Shared>(home, &prefix)? {
        if shared.kind == Kind::Proof && matches!(shared.backend, Backend::Local { .. }) {
            shared.expires_at = Some(expiry);
            changes.push(journal::put(key, &shared)?);
        }
    }
    if !changes.is_empty() {
        home.commit_with(None, &changes)?;
    }
    orbist_trace::event!("artifact.retention", "count": changes.len());
    Ok(())
}

pub fn sweep_proofs(
    home: &mut Coordinator,
    storage: &Path,
    now: Timestamp,
) -> Result<usize, ArtifactError> {
    let storage = storage.canonicalize()?;
    let mut removed = 0;
    for (key, shared) in journal::entries::<Shared>(home, "artifact/")? {
        if shared.kind != Kind::Proof
            || shared.pinned
            || shared.expires_at.is_none_or(|expiry| expiry > now)
            || shared.root != storage
            || !matches!(shared.backend, Backend::Local { peer } if peer == home.identity().node_key)
        {
            continue;
        }
        match fs::remove_file(storage.join(content_digest(key.as_bytes()))) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => home.commit_with(None, &[journal::delete(key)])?,
        }
        removed += 1;
    }
    orbist_trace::event!("artifact.swept", "removed": removed);
    Ok(removed)
}
