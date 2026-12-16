use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use orbist_protocol::{DeviceKey, ProtocolError};

#[derive(Debug, thiserror::Error)]
pub(crate) enum StateError {
    #[error("cannot use the state directory: {0}")]
    Io(#[from] io::Error),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error("the device key file is damaged")]
    DamagedKey,
    #[error("set --state, XDG_STATE_HOME, HOME or LOCALAPPDATA")]
    NoDirectory,
}

pub(crate) fn locate(chosen: Option<PathBuf>, role: &str) -> Result<PathBuf, StateError> {
    orbist_trace::skip!("Pure path choice without touching the filesystem");
    chosen
        .or_else(|| {
            env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .or_else(|| env::var_os("HOME").map(|home| Path::new(&home).join(".local/state")))
                .or_else(|| env::var_os("LOCALAPPDATA").map(PathBuf::from))
                .map(|base| base.join("orbist").join(role))
        })
        .ok_or(StateError::NoDirectory)
}

pub(crate) fn directory(chosen: Option<PathBuf>, role: &str) -> Result<PathBuf, StateError> {
    orbist_trace::skip!("Directory preparation; callers record what they do with the directory");
    let directory = locate(chosen, role)?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(&directory)?;
    Ok(directory)
}

pub(crate) fn device_key(directory: &Path) -> Result<DeviceKey, StateError> {
    let path = directory.join("device.key");
    match fs::read(&path) {
        Ok(bytes) => {
            let secret = bytes.try_into().map_err(|_| StateError::DamagedKey)?;
            Ok(DeviceKey::from_secret(&secret))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let key = DeviceKey::generate()?;
            let mut options = fs::File::options();
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.write(true).create_new(true).open(path)?;
            file.write_all(&key.secret())?;
            file.sync_all()?;
            Ok(key)
        }
        Err(error) => Err(error.into()),
    }
}
