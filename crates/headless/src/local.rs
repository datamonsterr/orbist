use std::{
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

use orbist_protocol::{LocalReply, LocalRequest, LocalView};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{mpsc, oneshot, watch},
};

const SOCKET: &str = "local.sock";
const LIMIT: usize = 16 << 20;
const QUEUE: usize = 16;

pub(crate) type Call = (LocalRequest, oneshot::Sender<LocalReply>);

pub(crate) fn socket(directory: &Path) -> PathBuf {
    directory.join(SOCKET)
}

async fn write<T: serde::Serialize>(stream: &mut UnixStream, message: &T) -> io::Result<()> {
    let frame = serde_json::to_vec(message)?;
    let length = u32::try_from(frame.len()).map_err(io::Error::other)?;
    stream.write_u32(length).await?;
    stream.write_all(&frame).await
}

async fn read<T: serde::de::DeserializeOwned>(stream: &mut UnixStream) -> io::Result<T> {
    let length = usize::try_from(stream.read_u32().await?).map_err(io::Error::other)?;
    if length > LIMIT {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let mut frame = vec![0; length];
    stream.read_exact(&mut frame).await?;
    Ok(serde_json::from_slice(&frame)?)
}

pub(crate) async fn call(directory: &Path, request: &LocalRequest) -> io::Result<LocalReply> {
    let mut stream = UnixStream::connect(socket(directory)).await?;
    write(&mut stream, request).await?;
    read(&mut stream).await
}

pub(crate) fn listen(
    directory: &Path,
    views: watch::Receiver<LocalView>,
) -> io::Result<mpsc::Receiver<Call>> {
    let path = socket(directory);
    match fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let owner = fs::metadata(&path)?.uid();
    let (calls, received) = mpsc::channel(QUEUE);
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                accepted = listener.accept() => accepted,
                () = calls.closed() => return,
            };
            let stream = match accepted {
                Ok((stream, _)) => stream,
                Err(error) => {
                    eprintln!("local api: {error}");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    continue;
                }
            };
            if stream.peer_cred().is_ok_and(|peer| peer.uid() == owner) {
                tokio::spawn(serve(stream, calls.clone(), views.clone()));
            }
        }
    });
    Ok(received)
}

async fn serve(
    mut stream: UnixStream,
    calls: mpsc::Sender<Call>,
    mut views: watch::Receiver<LocalView>,
) {
    loop {
        let Ok(request) = read::<LocalRequest>(&mut stream).await else {
            return;
        };
        if request == LocalRequest::Watch {
            loop {
                let view = views.borrow_and_update().clone();
                let sent = write(&mut stream, &LocalReply::View(Box::new(view))).await;
                if sent.is_err() || views.changed().await.is_err() {
                    return;
                }
            }
        }
        let (reply, replied) = oneshot::channel();
        if calls.send((request, reply)).await.is_err() {
            return;
        }
        let Ok(reply) = replied.await else {
            return;
        };
        if write(&mut stream, &reply).await.is_err() {
            return;
        }
    }
}
