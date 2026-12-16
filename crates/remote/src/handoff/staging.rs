use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{
    HANDOFF_STAGING_TTL, HandoffChunk, HandoffError, HandoffManifest, HandoffRefusal, VerifiedPack,
    expired, generate_handoff_id, invalid, is_valid_uuid, sha256_hex,
};

const META: &str = "staging.json";
const META_VERSION: u32 = 1;

#[must_use]
pub fn staging_root(data_dir: &Path) -> PathBuf {
    orbist_trace::skip!(
        "staging_root is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
    );
    data_dir.join("worktrees").join("handoff-staging")
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Meta {
    version: u32,
    created_at_ms: u64,
    manifest: HandoffManifest,
}

pub struct DiskStaging {
    dir: PathBuf,
    manifest: HandoffManifest,
    created_at: SystemTime,
}

fn io_failed(what: &str, error: &io::Error) -> HandoffError {
    orbist_trace::skip!(
        "io_failed is an internal helper of the handoff pack handling with no externally visible transition of its own"
    );
    HandoffError::new(HandoffRefusal::Failed, format!("{what}: {error}"))
}

fn millis(at: SystemTime) -> u64 {
    orbist_trace::skip!(
        "millis is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
    );
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn private_dir(path: &Path) -> io::Result<()> {
    orbist_trace::skip!(
        "private_dir handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    fs::create_dir_all(path)?;
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(io::Error::other("Invalid staging directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    orbist_trace::skip!(
        "write_atomic is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
    );
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent directory"))?;
    private_dir(parent)?;
    let suffix = generate_handoff_id().unwrap_or_else(|_| "tmp".to_owned());
    let temp = parent.join(format!(".tmp-{suffix}"));
    let mut file = open_private_new(&temp)?;
    let write_res = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_res {
        drop(fs::remove_file(&temp));
        return Err(err);
    }
    if let Err(err) = fs::rename(&temp, path) {
        drop(fs::remove_file(&temp));
        return Err(err);
    }
    #[cfg(unix)]
    if let Ok(dir) = File::open(parent) {
        drop(dir.sync_all());
    }
    Ok(())
}

fn open_private_new(path: &Path) -> io::Result<File> {
    orbist_trace::skip!(
        "open_private_new handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn remove_dir(dir: &Path) -> io::Result<()> {
    orbist_trace::skip!(
        "remove_dir is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
    );
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn read_meta(dir: &Path) -> Option<Meta> {
    orbist_trace::skip!(
        "read_meta is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
    );
    if !fs::symlink_metadata(dir).ok()?.is_dir()
        || !fs::symlink_metadata(dir.join(META)).ok()?.is_file()
    {
        return None;
    }
    let meta: Meta = serde_json::from_slice(&fs::read(dir.join(META)).ok()?).ok()?;
    (meta.version == META_VERSION).then_some(meta)
}

pub fn sweep_expired(root: &Path, now: SystemTime) -> io::Result<usize> {
    orbist_trace::skip!(
        "sweep_expired is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
    );
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut removed = 0;
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let is_staging = name.to_str().is_some_and(is_valid_uuid);
        if !is_staging || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let dir = entry.path();
        let started = match read_meta(&dir) {
            Some(meta) => UNIX_EPOCH + Duration::from_millis(meta.created_at_ms),
            None => match entry.metadata().and_then(|m| m.modified()) {
                Ok(modified) => modified,
                Err(_) => continue,
            },
        };
        if expired(started, now) {
            remove_dir(&dir)?;
            removed += 1;
        }
    }
    Ok(removed)
}

impl DiskStaging {
    pub fn resume(root: &Path, id: &str, now: SystemTime) -> Result<Self, HandoffError> {
        orbist_trace::skip!(
            "DiskStaging::resume is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        if !is_valid_uuid(id) {
            return Err(invalid("Invalid handoff id."));
        }
        let dir = root.join(id);
        let meta = read_meta(&dir).ok_or_else(|| invalid("No handoff is staged."))?;
        if meta.manifest.handoff_id != id {
            return Err(invalid("Mismatched handoff identity."));
        }
        meta.manifest.validate()?;
        let stage = Self {
            dir,
            manifest: meta.manifest,
            created_at: UNIX_EPOCH + Duration::from_millis(meta.created_at_ms),
        };
        stage.live(now)?;
        Ok(stage)
    }

    pub fn open(
        root: &Path,
        manifest: HandoffManifest,
        now: SystemTime,
    ) -> Result<Self, HandoffError> {
        orbist_trace::skip!(
            "DiskStaging::open is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        manifest.validate()?;
        sweep_expired(root, now).map_err(|e| io_failed("Cannot sweep handoff staging", &e))?;
        let dir = root.join(&manifest.handoff_id);
        if let Some(meta) = read_meta(&dir) {
            if meta.manifest != manifest {
                return Err(invalid(
                    "This handoff id was already used with a different manifest.",
                ));
            }
            let created_at = UNIX_EPOCH + Duration::from_millis(meta.created_at_ms);
            let stage = Self {
                dir,
                manifest,
                created_at,
            };
            stage.live(now)?;
            return Ok(stage);
        }
        remove_dir(&dir).map_err(|e| io_failed("Cannot clear handoff staging", &e))?;
        private_dir(root)
            .and_then(|()| private_dir(&dir))
            .map_err(|e| io_failed("Cannot create handoff staging", &e))?;
        let meta = Meta {
            version: META_VERSION,
            created_at_ms: millis(now),
            manifest: manifest.clone(),
        };
        let bytes = serde_json::to_vec(&meta)
            .map_err(|e| io_failed("Cannot record handoff staging", &io::Error::other(e)))?;
        if let Err(e) = write_atomic(&dir.join(META), &bytes) {
            drop(remove_dir(&dir));
            return Err(io_failed("Cannot record handoff staging", &e));
        }
        Ok(Self {
            dir,
            manifest,
            created_at: UNIX_EPOCH + Duration::from_millis(meta.created_at_ms),
        })
    }

    #[must_use]
    pub fn manifest(&self) -> &HandoffManifest {
        orbist_trace::skip!(
            "DiskStaging::manifest is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
        );
        &self.manifest
    }

    fn chunk_path(&self, index: usize) -> PathBuf {
        orbist_trace::skip!(
            "DiskStaging::chunk_path is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
        );
        self.dir.join(format!("chunk-{index:05}"))
    }

    fn live(&self, now: SystemTime) -> Result<(), HandoffError> {
        orbist_trace::skip!(
            "DiskStaging::live is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
        );
        if expired(self.created_at, now) {
            drop(remove_dir(&self.dir));
            return Err(HandoffError::new(
                HandoffRefusal::StagingExpired,
                format!(
                    "The handoff exceeded {}s; its staging was removed.",
                    HANDOFF_STAGING_TTL.as_secs()
                ),
            ));
        }
        Ok(())
    }

    pub fn accept(&mut self, chunk: &HandoffChunk, now: SystemTime) -> Result<(), HandoffError> {
        orbist_trace::skip!(
            "DiskStaging::accept is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        self.live(now)?;
        if chunk.handoff_id != self.manifest.handoff_id {
            return Err(invalid("The chunk belongs to another handoff."));
        }
        let index = usize::try_from(chunk.index)
            .map_err(|_| invalid("Chunk index overflows platform size."))?;
        let Some(expected) = self.manifest.chunk_sha256.get(index) else {
            return Err(invalid(format!(
                "Chunk {index} is past the end of the pack."
            )));
        };
        if chunk.bytes.len() != self.manifest.chunk_len(index)
            || chunk.sha256 != *expected
            || sha256_hex(&chunk.bytes) != *expected
        {
            return Err(HandoffError::new(
                HandoffRefusal::ChecksumMismatch,
                format!("Chunk {index} does not match its SHA-256; send it again."),
            ));
        }
        write_atomic(&self.chunk_path(index), &chunk.bytes)
            .map_err(|e| io_failed("Cannot store a handoff chunk", &e))
    }

    #[must_use]
    pub fn missing(&self) -> Vec<u32> {
        orbist_trace::skip!(
            "DiskStaging::missing is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
        );
        (0..self.manifest.chunk_count())
            .filter(|&i| {
                let expected = u64::try_from(self.manifest.chunk_len(i)).unwrap_or(u64::MAX);
                fs::symlink_metadata(self.chunk_path(i))
                    .map_or(true, |m| !m.is_file() || m.len() != expected)
            })
            .filter_map(|i| u32::try_from(i).ok())
            .collect()
    }

    pub fn chunk(&self, index: u32, now: SystemTime) -> Result<Vec<u8>, HandoffError> {
        orbist_trace::skip!(
            "DiskStaging::chunk is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        self.live(now)?;
        let index = usize::try_from(index).map_err(|_| invalid("Invalid chunk index."))?;
        let digest = self
            .manifest
            .chunk_sha256
            .get(index)
            .ok_or_else(|| invalid("Invalid chunk index."))?;
        let path = self.chunk_path(index);
        let meta =
            fs::symlink_metadata(&path).map_err(|e| io_failed("Missing handoff chunk", &e))?;
        if !meta.is_file()
            || usize::try_from(meta.len()).ok() != Some(self.manifest.chunk_len(index))
        {
            return Err(invalid("Invalid handoff chunk."));
        }
        let bytes = fs::read(&path).map_err(|e| io_failed("Cannot read a handoff chunk", &e))?;
        if sha256_hex(&bytes) != *digest {
            drop(fs::remove_file(&path));
            return Err(HandoffError::new(
                HandoffRefusal::ChecksumMismatch,
                format!("Stored chunk {index} changed on disk."),
            ));
        }
        Ok(bytes)
    }

    pub fn verified(&self, now: SystemTime) -> Result<VerifiedPack, HandoffError> {
        orbist_trace::skip!(
            "DiskStaging::verified is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
        );
        self.live(now)?;
        let missing = self.missing();
        if !missing.is_empty() {
            return Err(invalid(format!(
                "{} chunks are still missing.",
                missing.len()
            )));
        }
        let capacity = usize::try_from(self.manifest.pack_bytes).unwrap_or(0);
        let mut bytes = Vec::with_capacity(capacity);
        for index in 0..self.manifest.chunk_count() {
            let index = u32::try_from(index).map_err(|_| invalid("Invalid chunk index."))?;
            let chunk = self.chunk(index, now)?;
            bytes.extend_from_slice(&chunk);
        }
        let pack = VerifiedPack {
            manifest: self.manifest.clone(),
            bytes,
        };
        pack.verify()?;
        Ok(pack)
    }

    pub fn finish(self, now: SystemTime) -> Result<VerifiedPack, HandoffError> {
        orbist_trace::skip!(
            "DiskStaging::finish is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        let pack = self.verified(now)?;
        drop(remove_dir(&self.dir));
        Ok(pack)
    }

    pub fn abort(self) -> Result<(), HandoffError> {
        orbist_trace::skip!(
            "DiskStaging::abort is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        remove_dir(&self.dir).map_err(|e| io_failed("Cannot remove handoff staging", &e))
    }
}
