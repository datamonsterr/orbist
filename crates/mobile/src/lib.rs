#![cfg(unix)]
//! Standalone phone host. Keep one Host per state directory and run serve on Tokio.
mod board;
mod tls;
mod transport;

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rcgen::KeyPair;
use ring::digest::{Digest, SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, File, OpenOptions},
    io::Write,
    net::SocketAddr,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, sync::broadcast};
use tokio_rustls::TlsAcceptor;

#[derive(Clone, Serialize, Deserialize, Default)]
struct Data {
    key: String,
    phones: BTreeMap<String, Phone>,
    board: board::Board,
}

#[derive(Clone, Serialize, Deserialize)]
struct Phone {
    id: String,
    name: String,
    system: String,
}

struct Inner {
    dir: PathBuf,
    directory: File,
    invite: Option<(Digest, Instant)>,
    used_invite: Option<(Digest, Instant)>,
    data: Data,
    seq: u64,
    changes: broadcast::Sender<Arc<Value>>,
    events: broadcast::Sender<Value>,
}

#[derive(Clone)]
pub struct Host {
    inner: Arc<Mutex<Inner>>,
    tls: TlsAcceptor,
    pin: String,
    addr: SocketAddr,
}

fn token() -> Result<String> {
    let mut bytes = [0; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("random source unavailable"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}

impl Inner {
    fn commit(&mut self, next: Data) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer(&mut tmp, &next)?;
        tmp.as_file().sync_all()?;
        tmp.persist(self.dir.join("state.json"))?;
        self.data = next;
        self.directory.sync_all()?;
        Ok(())
    }
    fn revoke(&mut self, id: &str) -> Result<()> {
        let mut next = self.data.clone();
        next.phones.retain(|_, phone| phone.id != id);
        ensure!(next.phones.len() < self.data.phones.len(), "unknown device");
        self.commit(next)?;
        self.changes.send(Arc::new(Value::Null)).ok();
        Ok(())
    }
    fn push(&mut self, channel: &str, payload: Value) {
        self.seq += 1;
        self.changes
            .send(Arc::new(
                json!({"t":"push","seq":self.seq,"channel":channel,"payload":payload}),
            ))
            .ok();
    }
}

impl Host {
    pub async fn bind(dir: &Path, addr: SocketAddr) -> Result<(Self, TcpListener)> {
        use std::net::IpAddr;
        ensure!(
            match addr.ip() {
                IpAddr::V4(ip) =>
                    ip.is_loopback()
                        || ip.is_private()
                        || matches!(ip.octets(), [100, 64..=127, _, _]),
                IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
            },
            "choose a loopback, private LAN or overlay address"
        );
        let listener = TcpListener::bind(addr).await?;
        let addr = listener.local_addr()?;
        DirBuilder::new().mode(0o700).recursive(true).create(dir)?;
        let meta = dir.symlink_metadata()?;
        ensure!(
            meta.is_dir() && meta.permissions().mode() & 0o077 == 0,
            "state requires a private directory (0700)"
        );
        let lock = File::open(dir)?;
        lock.try_lock().context("state already open")?;
        let path = dir.join("state.json");
        let data = match path.symlink_metadata() {
            Ok(meta) => {
                ensure!(
                    meta.is_file() && meta.permissions().mode() & 0o077 == 0,
                    "state requires private file (0600)"
                );
                serde_json::from_slice(&fs::read(&path)?)?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Data {
                key: KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?.serialize_pem(),
                ..Default::default()
            },
            Err(e) => return Err(e.into()),
        };
        let (tls, pin) = tls::server(&KeyPair::from_pem(&data.key)?)?;
        let mut inner = Inner {
            dir: dir.into(),
            directory: lock,
            invite: None,
            used_invite: None,
            data,
            seq: 0,
            changes: broadcast::channel(32).0,
            events: broadcast::channel(64).0,
        };
        if !path.try_exists()? {
            inner.commit(inner.data.clone())?;
        }
        Ok((
            Self {
                inner: Arc::new(Mutex::new(inner)),
                tls,
                pin,
                addr,
            },
            listener,
        ))
    }
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Inner>> {
        self.inner
            .lock()
            .map_err(|_| anyhow::anyhow!("state unavailable"))
    }
    pub fn invite(&self) -> Result<String> {
        let code = token()?;
        self.lock()?.invite = Some((
            digest(&SHA256, code.as_bytes()),
            Instant::now() + Duration::from_secs(300),
        ));
        Ok(format!(
            "orbist://join?as=view&at={}&key={}&code={code}",
            self.addr, self.pin
        ))
    }
    pub fn events(&self) -> Result<broadcast::Receiver<Value>> {
        Ok(self.lock()?.events.subscribe())
    }
    pub fn command(&self, line: &str) -> Result<Value> {
        let (cmd, arg) = line.split_once(' ').unwrap_or((line, ""));
        let mut inner = self.lock()?;
        match cmd {
            "list" => Ok(json!(inner.data.phones.values().collect::<Vec<_>>())),
            "history" => Ok(json!(inner.data.board.history)),
            "remove" => {
                inner.revoke(arg)?;
                Ok(json!("removed"))
            }
            _ => inner.operator(cmd, arg),
        }
    }
}

#[cfg(test)]
mod tests;
