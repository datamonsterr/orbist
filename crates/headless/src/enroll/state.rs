use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
};

use orbist_fleet::enrollment::WorkerProfile;
use orbist_protocol::{Role, Timestamp};
use serde::{Deserialize, Serialize};

const PENDING_FILE: &str = "enroll-request.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrollmentPhase {
    Pending,
    Approved,
    Enrolled,
    Denied,
    Revoked,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingEnrollment {
    pub request_id: String,
    pub environment_id: String,
    pub device_name: String,
    pub worker_fingerprint: String,
    pub home_fingerprint: String,
    pub home_addresses: Vec<SocketAddr>,
    pub requested_role: Role,
    pub requested_profile: WorkerProfile,
    pub compare_code: String,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
    pub phase: EnrollmentPhase,
    pub approved_role: Option<Role>,
    pub approved_profile: Option<WorkerProfile>,
}

impl PendingEnrollment {
    #[must_use]
    pub fn is_resumable(&self, now: Timestamp) -> bool {
        orbist_trace::skip!(
            "PendingEnrollment::is_resumable is a pure read over its arguments and records nothing"
        );
        matches!(
            self.phase,
            EnrollmentPhase::Pending | EnrollmentPhase::Approved
        ) && now < self.expires_at
    }
}

fn state_path(directory: &Path) -> PathBuf {
    orbist_trace::skip!("state_path is a pure read over its arguments and records nothing");
    directory.join(PENDING_FILE)
}

pub fn load(directory: &Path) -> io::Result<Option<PendingEnrollment>> {
    orbist_trace::skip!("load is a storage helper and its caller records the resulting transition");
    let path = state_path(directory);
    match fs::read(&path) {
        Ok(bytes) => {
            let parsed = serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            Ok(Some(parsed))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn save(directory: &Path, state: &PendingEnrollment) -> io::Result<()> {
    orbist_trace::skip!("save is a storage helper and its caller records the resulting transition");
    fs::create_dir_all(directory)?;
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let temp = directory.join(format!(".{PENDING_FILE}.{}.tmp", state.request_id));
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let write_result = (|| {
        let mut file = options.open(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&temp, state_path(directory))
    })();
    if write_result.is_err() && temp.exists() {
        let _removed = fs::remove_file(&temp);
    }
    write_result
}

pub fn clear(directory: &Path) -> io::Result<()> {
    orbist_trace::skip!(
        "clear is a storage helper and its caller records the resulting transition"
    );
    match fs::remove_file(state_path(directory)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
