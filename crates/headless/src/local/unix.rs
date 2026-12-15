use std::{
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

use tokio::net::{UnixListener, UnixStream};

fn socket(directory: &Path) -> PathBuf {
    directory.join("local.sock")
}

pub(super) async fn connect(directory: &Path) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(socket(directory)).await?;
    if stream.peer_cred()?.uid() != UnixStream::pair()?.0.peer_cred()?.uid() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(stream)
}

pub(super) struct Listener {
    listener: UnixListener,
    owner: u32,
}

impl Listener {
    pub(super) fn bind(directory: &Path) -> io::Result<Self> {
        let path = socket(directory);
        match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let owner = fs::metadata(&path)?.uid();
        Ok(Self { listener, owner })
    }

    pub(super) async fn accept(&self) -> io::Result<UnixStream> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            if stream
                .peer_cred()
                .is_ok_and(|peer| peer.uid() == self.owner)
            {
                return Ok(stream);
            }
        }
    }
}
