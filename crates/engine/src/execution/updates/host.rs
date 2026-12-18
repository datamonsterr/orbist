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

use super::{
    ArtifactKind, Drain, InstallError, InstallStep, ReleaseChannel, ReleaseManifest, UpdateHost,
    verify,
};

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

#[derive(Debug, Error)]
pub enum FeedError {
    #[error("update feed URL must use HTTPS")]
    InsecureUrl,
    #[error("no {channel} release manifest is published yet (HTTP 404)")]
    NotFound { channel: &'static str },
    #[error("the release manifest returned HTTP {0}")]
    Status(u16),
    #[error("could not reach the update server: {0}")]
    Network(String),
    #[error("invalid release manifest: {0}")]
    Manifest(String),
    #[error("the release manifest does not offer a {channel} release")]
    Ineligible { channel: &'static str },
    #[error("the release manifest failed contract validation")]
    Contract,
    #[error("the release manifest signature could not be fetched: {0}")]
    MissingSignature(String),
    #[error("the release manifest signature is invalid")]
    InvalidSignature,
}

pub struct ReleaseHost {
    program: PathBuf,
    key: Option<PublicKey>,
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
        orbist_trace::skip!("Delegates to the keyed update host constructor");
        Self::for_updates(program, Some(key))
    }

    #[must_use]
    pub fn configured_key() -> Option<String> {
        orbist_trace::skip!("Update key configuration must stay out of traces");
        env::var("ORBIST_UPDATE_KEY")
            .ok()
            .or_else(|| option_env!("ORBIST_EMBEDDED_UPDATE_KEY").map(str::to_owned))
            .filter(|key| !key.trim().is_empty())
    }

    #[must_use]
    pub fn packaged(program: &Path) -> bool {
        orbist_trace::skip!("Avoid recording executable paths or environment values");
        program.starts_with("/usr") || env::var("ORBIST_PACKAGED").as_deref() == Ok("1")
    }

    pub fn for_updates(program: &Path, key: Option<&str>) -> Result<Self, HostError> {
        orbist_trace::skip!("Host configuration contains the update verification key");
        let key = key
            .map(|key| {
                PublicKey::from_base64(key.trim())
                    .or_else(|_| PublicKey::decode(key.trim()))
                    .map_err(|_| HostError::Key)
            })
            .transpose()?;
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(DOWNLOAD_TIMEOUT))
            .build()
            .into();
        Ok(Self {
            program: program.to_owned(),
            key,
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

    fn get_checked(
        &self,
        url: &str,
        limit: u64,
        channel: &'static str,
    ) -> Result<Vec<u8>, FeedError> {
        orbist_trace::skip!("Fetches update bytes without recording feed URLs");
        if !(url.starts_with("https://") || local(url)) {
            return Err(FeedError::InsecureUrl);
        }
        let mut response = self.agent.get(url).call().map_err(|error| match error {
            ureq::Error::StatusCode(404) => FeedError::NotFound { channel },
            ureq::Error::StatusCode(code) => FeedError::Status(code),
            other => FeedError::Network(other.to_string()),
        })?;
        response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|error| FeedError::Network(error.to_string()))
    }

    fn get(&self, url: &str, limit: u64) -> Option<Vec<u8>> {
        orbist_trace::skip!("Delegates to get_checked without tracing feed URLs");
        self.get_checked(url, limit, "").ok()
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

    fn fetch_one(
        &self,
        url: &str,
        channel: ReleaseChannel,
        feed_channel: &'static str,
    ) -> Result<(semver::Version, (String, String)), FeedError> {
        orbist_trace::skip!("Fetches and validates one manifest feed without tracing payloads");
        let bytes = self.get_checked(url, METADATA_LIMIT, feed_channel)?;
        let raw =
            String::from_utf8(bytes).map_err(|error| FeedError::Manifest(error.to_string()))?;
        let offered: ReleaseManifest =
            serde_json::from_str(&raw).map_err(|error| FeedError::Manifest(error.to_string()))?;
        let version = offered.candidate(channel).ok_or(FeedError::Ineligible {
            channel: channel.name(),
        })?;
        if offered.schema_version != verify::SCHEMA
            || !offered.release_notes_url.starts_with("https://")
        {
            return Err(FeedError::Contract);
        }
        let signature = if self.key.is_some() {
            let signature_bytes = self
                .get_checked(&format!("{url}{SIGNATURE}"), METADATA_LIMIT, feed_channel)
                .map_err(|error| FeedError::MissingSignature(error.to_string()))?;
            let signature = String::from_utf8(signature_bytes)
                .map_err(|error| FeedError::MissingSignature(error.to_string()))?;
            if !self.signed(raw.as_bytes(), &signature) {
                return Err(FeedError::InvalidSignature);
            }
            signature
        } else {
            String::new()
        };
        Ok((version, (raw, signature)))
    }

    pub fn fetch_channel(
        &mut self,
        channel: ReleaseChannel,
        override_url: Option<&str>,
    ) -> Result<String, FeedError> {
        let first = (
            override_url.map_or_else(|| channel.feed_url(), str::to_owned),
            channel.name(),
        );
        let stable = (override_url.is_none() && channel == ReleaseChannel::Nightly).then(|| {
            (
                ReleaseChannel::Stable.feed_url(),
                ReleaseChannel::Stable.name(),
            )
        });
        let mut best: Option<(semver::Version, (String, String))> = None;
        let mut first_error = None;
        for (url, feed_channel) in std::iter::once(first).chain(stable) {
            match self.fetch_one(&url, channel, feed_channel) {
                Ok(candidate) => {
                    if best
                        .as_ref()
                        .is_none_or(|current| candidate.0.cmp_precedence(&current.0).is_gt())
                    {
                        best = Some(candidate);
                    }
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        self.manifest = best.map(|(_, manifest)| manifest);
        orbist_trace::event!("update.feed", "found": self.manifest.is_some());
        if let Some((raw, _)) = &self.manifest {
            return Ok(raw.clone());
        }
        Err(first_error.unwrap_or(FeedError::NotFound {
            channel: channel.name(),
        }))
    }

    pub fn channel_latest(
        &mut self,
        channel: ReleaseChannel,
        override_url: Option<&str>,
    ) -> Option<String> {
        orbist_trace::skip!("fetch_channel records update.feed");
        self.fetch_channel(channel, override_url).ok()
    }

    fn signed(&self, payload: &[u8], signature: &str) -> bool {
        orbist_trace::skip!("Do not record signature or payload data");
        let Some(key) = &self.key else { return false };
        Signature::decode(signature)
            .is_ok_and(|signature| key.verify(payload, &signature, false).is_ok())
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

    fn reinstate(&self, previous: &Path) -> bool {
        orbist_trace::skip!("Rollback reports only its outcome without executable paths");
        if !previous.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
            return false;
        }
        if !cfg!(windows) || !self.program.exists() {
            return fs::rename(previous, &self.program).is_ok();
        }
        let failed = sibling(&self.program, ".failed");
        if fs::rename(&self.program, &failed).is_err() {
            return false;
        }
        if fs::rename(previous, &self.program).is_err() {
            let _restored = fs::rename(failed, &self.program);
            return false;
        }
        let _discarded = fs::remove_file(failed);
        true
    }

    fn healthy(&self, version: &str) -> Result<(), InstallError> {
        let output = Command::new(&self.program)
            .args(&self.probe)
            .output()
            .map_err(failed)?;
        let reported = String::from_utf8_lossy(&output.stdout);
        orbist_trace::skip!("Health probe output may contain private command data");
        let expected = version.strip_prefix('v').unwrap_or(version);
        let matches = reported
            .split_whitespace()
            .any(|word| word.strip_prefix('v').unwrap_or(word) == expected);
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
        orbist_trace::skip!("Recovery reports rollback status without executable paths");
        if self.key.is_none() || Self::packaged(&self.program) {
            return false;
        }
        let staged = self.staged();
        if staged.exists() && self.program.is_file() {
            return fs::remove_file(staged).is_ok();
        }
        let _discarded = fs::remove_file(staged);
        self.reinstate(&self.previous())
    }

    fn apply(&mut self, version: &str, step: InstallStep<'_>) -> Result<(), InstallError> {
        orbist_trace::skip!("Installation steps may include raw archive data");
        if self.key.is_none() || Self::packaged(&self.program) {
            return Err(InstallError::Failed("notify-only installation".to_owned()));
        }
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
