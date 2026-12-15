use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::Duration,
};

use orbist_fleet::{Durable, ReplicaError};
use orbist_protocol::{LocalReply, LocalRequest, LocalView};
use orbist_store::{Change, Record, Scope};

const SOCKET: &str = "local.sock";
const PATIENCE: Duration = Duration::from_secs(35);
const RECONNECT: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Shared {
    revision: Mutex<String>,
    watched: Mutex<Option<LocalView>>,
}

#[derive(Clone)]
pub(super) struct Api {
    socket: PathBuf,
    shared: Arc<Shared>,
}

fn held<T>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

fn send(stream: &mut UnixStream, request: &LocalRequest) -> io::Result<()> {
    let frame = serde_json::to_vec(request)?;
    let length = u32::try_from(frame.len()).map_err(io::Error::other)?;
    stream.write_all(&length.to_be_bytes())?;
    stream.write_all(&frame)
}

fn receive(stream: &mut UnixStream) -> io::Result<LocalReply> {
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = u64::from(u32::from_be_bytes(length));
    let mut frame = Vec::new();
    stream.take(length).read_to_end(&mut frame)?;
    Ok(serde_json::from_slice(&frame)?)
}

pub(super) fn answers(directory: &Path) -> bool {
    UnixStream::connect(directory.join(SOCKET)).is_ok()
}

impl Api {
    pub(super) fn new(directory: &Path) -> Self {
        Self {
            socket: directory.join(SOCKET),
            shared: Arc::default(),
        }
    }

    pub(super) fn reply(&self, request: &LocalRequest) -> Result<LocalReply, String> {
        let exchange = || {
            let mut stream = UnixStream::connect(&self.socket)?;
            stream.set_read_timeout(Some(PATIENCE))?;
            stream.set_write_timeout(Some(PATIENCE))?;
            send(&mut stream, request)?;
            receive(&mut stream)
        };
        match exchange() {
            Ok(LocalReply::Refused { reason }) => Err(reason),
            Ok(reply) => Ok(reply),
            Err(error) => Err(format!("the Orbist service does not answer: {error}")),
        }
    }

    pub(super) fn done(&self, request: &LocalRequest) -> Result<(), String> {
        self.reply(request).map(drop)
    }

    pub(super) fn view(&self) -> Option<LocalView> {
        match self.reply(&LocalRequest::View) {
            Ok(LocalReply::View(view)) => Some(*view),
            Ok(_) => None,
            Err(error) => {
                eprintln!("Cannot read the view: {error}");
                None
            }
        }
    }

    pub(super) fn revision(&self) -> String {
        held(&self.shared.revision).clone()
    }

    pub(super) fn watched(&self) -> Option<LocalView> {
        held(&self.shared.watched).clone()
    }

    pub(super) fn watch(&self) {
        let socket = self.socket.clone();
        let shared = Arc::downgrade(&self.shared);
        thread::spawn(move || {
            loop {
                let watching = UnixStream::connect(&socket).and_then(|mut stream| {
                    send(&mut stream, &LocalRequest::Watch)?;
                    loop {
                        let LocalReply::View(view) = receive(&mut stream)? else {
                            return Ok(());
                        };
                        let Some(shared) = shared.upgrade() else {
                            return Ok(());
                        };
                        *held(&shared.watched) = Some(*view);
                    }
                });
                if shared.strong_count() == 0 {
                    return;
                }
                drop(watching);
                thread::sleep(RECONNECT);
            }
        });
    }
}

impl Durable for Api {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        let name = serde_json::to_value(scope)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .ok_or(ReplicaError::Unreplicated)?;
        let reply = self.reply(&LocalRequest::Records { scope: name });
        let Ok(LocalReply::Records { revision, records }) = reply else {
            return Err(ReplicaError::Unreplicated);
        };
        if scope == Scope::Engine {
            *held(&self.shared.revision) = revision;
        }
        records
            .into_iter()
            .map(|record| serde_json::from_value(record).map_err(|_| ReplicaError::Unreplicated))
            .collect()
    }

    fn record(&mut self, _changes: &[Change]) -> Result<(), ReplicaError> {
        Err(ReplicaError::Unreplicated)
    }
}
