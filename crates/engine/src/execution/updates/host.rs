use std::{
    cell::RefCell,
    collections::BTreeMap,
    env, fs,
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use flate2::read::GzDecoder;
use minisign_verify::{PublicKey, Signature};
use thiserror::Error;

use super::{ArtifactKind, Drain, InstallError, InstallStep, UpdateHost};

const DOWNLOAD_LIMIT: u64 = 1 << 30;
const METADATA_LIMIT: u64 = 1 << 20;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
const SIGNATURE: &str = ".minisig";
const BINARIES: [&str; 2] = ["orbist", "orbist.exe"];

#[derive(Debug, Error)]
pub enum HostError {
    #[error("the release key is not a minisign public key")]
    Key,
}

pub struct ReleaseHost {
    program: PathBuf,
    key: PublicKey,
    agent: ureq::Agent,
    drain: Drain,
    manifest: Option<(String, String)>,
    signatures: RefCell<BTreeMap<usize, String>>,
    probe: Vec<String>,
    kind: ArtifactKind,
}

fn local(url: &str) -> bool {
    url.starts_with("http://127.0.0.1:") || url.starts_with("http://[::1]:")
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn failed(error: impl std::fmt::Display) -> InstallError {
    InstallError::Failed(error.to_string())
}

fn unpack(archive: &[u8]) -> io::Result<Vec<u8>> {
    let mut binary = Vec::new();
    if archive.starts_with(b"PK") {
        let mut zip = zip::ZipArchive::new(Cursor::new(archive))?;
        let mut entry = zip.by_name(BINARIES[1])?;
        entry.read_to_end(&mut binary)?;
        return Ok(binary);
    }
    for entry in tar::Archive::new(GzDecoder::new(archive)).entries()? {
        let mut entry = entry?;
        if BINARIES
            .iter()
            .any(|name| entry.path().is_ok_and(|path| path == Path::new(name)))
        {
            entry.read_to_end(&mut binary)?;
            return Ok(binary);
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

impl ReleaseHost {
    pub fn new(program: &Path, key: &str) -> Result<Self, HostError> {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(DOWNLOAD_TIMEOUT))
            .build()
            .into();
        Ok(Self {
            program: program.to_owned(),
            key: PublicKey::from_base64(key).map_err(|_| HostError::Key)?,
            agent,
            drain: Drain::Quiet,
            manifest: None,
            signatures: RefCell::default(),
            kind: ArtifactKind::Desktop,
            probe: vec!["--version".to_owned()],
        })
    }

    pub fn set_drain(&mut self, drain: Drain) {
        self.drain = drain;
    }

    pub fn set_artifact_kind(&mut self, kind: ArtifactKind) {
        self.kind = kind;
    }

    pub fn set_probe(&mut self, arguments: &[&str]) {
        self.probe = arguments.iter().map(ToString::to_string).collect();
    }

    fn get(&self, url: &str, limit: u64) -> Option<Vec<u8>> {
        if !(url.starts_with("https://") || local(url)) {
            return None;
        }
        let mut response = self.agent.get(url).call().ok()?;
        response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .ok()
    }

    fn signature(&self, url: &str) -> Option<String> {
        let bytes = self.get(&format!("{url}{SIGNATURE}"), METADATA_LIMIT)?;
        String::from_utf8(bytes).ok()
    }

    pub fn latest(&mut self, url: &str) -> Option<String> {
        let manifest = String::from_utf8(self.get(url, METADATA_LIMIT)?).ok()?;
        let signature = self.signature(url).unwrap_or_default();
        self.manifest = Some((manifest.clone(), signature));
        Some(manifest)
    }

    fn signed(&self, payload: &[u8], signature: &str) -> bool {
        Signature::decode(signature)
            .is_ok_and(|signature| self.key.verify(payload, &signature, false).is_ok())
    }

    fn staged(&self) -> PathBuf {
        sibling(&self.program, ".staged")
    }

    fn previous(&self) -> PathBuf {
        sibling(&self.program, ".previous")
    }

    fn stage(&self, archive: &[u8]) -> io::Result<()> {
        let staged = self.staged();
        let parent = staged
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut pending = tempfile::NamedTempFile::new_in(parent)?;
        pending.write_all(&unpack(archive)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = match fs::metadata(&self.program) {
                Ok(current) => 0o700 | (current.permissions().mode() & 0o055),
                Err(error) if error.kind() == io::ErrorKind::NotFound => 0o755,
                Err(error) => return Err(error),
            };
            pending
                .as_file()
                .set_permissions(fs::Permissions::from_mode(mode))?;
        }
        pending.as_file().sync_all()?;
        pending.persist(staged)?;
        Ok(())
    }

    fn swap(&self) -> io::Result<()> {
        let staged = self.staged();
        if !staged.exists() {
            return self
                .previous()
                .exists()
                .then_some(())
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no staged release"));
        }
        if self.program.exists() {
            fs::rename(&self.program, self.previous())?;
        }
        fs::rename(staged, &self.program)
    }

    fn healthy(&self, version: &str) -> Result<(), InstallError> {
        let output = Command::new(&self.program)
            .args(&self.probe)
            .output()
            .map_err(failed)?;
        let reported = String::from_utf8_lossy(&output.stdout);
        let matches = reported.split_whitespace().any(|word| word == version);
        (output.status.success() && matches)
            .then_some(())
            .ok_or_else(|| InstallError::Failed("health check failed".to_owned()))
    }
}

impl UpdateHost for ReleaseHost {
    fn drain(&mut self) -> Drain {
        self.drain
    }

    fn target(&self) -> (String, String) {
        let arch = match env::consts::ARCH {
            "aarch64" => "arm64",
            other => other,
        };
        (env::consts::OS.to_owned(), arch.to_owned())
    }

    fn artifact_kind(&self) -> ArtifactKind {
        self.kind
    }

    fn download(&mut self, url: &str) -> Option<Vec<u8>> {
        let payload = self.get(url, DOWNLOAD_LIMIT)?;
        let signature = self.signature(url).unwrap_or_default();
        self.signatures
            .borrow_mut()
            .insert(payload.len(), signature);
        Some(payload)
    }

    fn metadata_signed(&self, manifest: &str) -> bool {
        self.manifest.as_ref().is_some_and(|(fetched, signature)| {
            fetched == manifest && self.signed(manifest.as_bytes(), signature)
        })
    }

    fn platform_signed(&self, payload: &[u8]) -> bool {
        self.signatures
            .borrow()
            .get(&payload.len())
            .is_some_and(|signature| self.signed(payload, signature))
    }

    fn free_bytes(&self) -> u64 {
        free_bytes(self.program.parent())
    }

    fn reads_current_data(&self, _version: &str) -> bool {
        true
    }

    fn restore(&mut self, _version: &str) -> bool {
        let _discarded = fs::remove_file(self.staged()).is_ok();
        let previous = self.previous();
        if previous.exists() {
            fs::rename(previous, &self.program).is_ok()
        } else {
            self.program.exists()
        }
    }

    fn apply(&mut self, version: &str, step: InstallStep<'_>) -> Result<(), InstallError> {
        match step {
            InstallStep::Stage(archive) => self.stage(archive).map_err(failed),
            InstallStep::Swap => self.swap().map_err(failed),
            InstallStep::Migrate => Ok(()),
            InstallStep::Health => self.healthy(version),
        }
    }
}

fn free_bytes(directory: Option<&Path>) -> u64 {
    directory
        .and_then(|directory| fs4::available_space(directory).ok())
        .unwrap_or_default()
}
