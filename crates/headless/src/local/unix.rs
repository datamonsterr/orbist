use std::{
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

use tokio::net::{UnixListener, UnixStream};

fn socket(directory: &Path) -> io::Result<PathBuf> {
    orbist_trace::skip!("Pure path resolution; callers record connection outcomes");
    super::socket::local_socket(directory)
}

pub(super) async fn connect(directory: &Path) -> io::Result<UnixStream> {
    orbist_trace::skip!("Callers record connection outcomes without exposing the socket path");
    let stream = UnixStream::connect(socket(directory)?).await?;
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
        orbist_trace::skip!(
            "The service records its start; the socket path stays out of the trace"
        );
        let path = socket(directory)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_long_data_directory_binds_and_connects() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("a".repeat(60)).join("b".repeat(60));
        let socket = socket(&directory).unwrap();
        assert_ne!(socket, directory.join("local.sock"));
        let listener = Listener::bind(&directory).unwrap();
        let owner = listener.owner;
        let accepted = tokio::spawn(async move { listener.accept().await.map(drop) });
        let stream = connect(&directory).await.unwrap();
        let seen = stream.peer_cred().map(|peer| peer.uid());
        tokio::time::timeout(std::time::Duration::from_secs(10), accepted)
            .await
            .unwrap_or_else(|_| {
                panic!("accept never returned; socket owner {owner}, client sees {seen:?}")
            })
            .unwrap()
            .unwrap();
        fs::remove_file(socket).unwrap();
    }
}
