use crate::{
    Backend,
    outbox::{Action, Authority, Grants, Outbox},
    serve_connection, tls,
};
use axum::{Json, http::StatusCode};
use tokio::sync::Semaphore;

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
    future::ready,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    offline: Option<Authority>,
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

pub(crate) fn token() -> Result<String> {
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
        if let Some(home) = &mut next.offline {
            home.revoke(id);
        }
        self.commit(next)?;
        self.changes.send(Arc::new(Value::Null)).ok();
        Ok(())
    }
    fn offline(&self, workspace: &str) -> Result<Authority> {
        if let Some(home) = &self.data.offline {
            return Ok(home.clone());
        }
        let mut home = Authority::new(workspace, 1)?;
        for phone in self.data.phones.values() {
            home.enroll(&phone.id, Grants::default())?;
        }
        Ok(home)
    }

    fn update_offline<T>(
        &mut self,
        workspace: &str,
        update: impl FnOnce(&mut Authority) -> Result<T>,
    ) -> Result<T> {
        let mut home = self.offline(workspace)?;
        let result = update(&mut home)?;
        self.save_offline(home)?;
        Ok(result)
    }

    fn save_offline(&mut self, home: Authority) -> Result<()> {
        let mut next = self.data.clone();
        next.phones.retain(|_, phone| home.enrolled(&phone.id));
        let removed = next.phones.len() != self.data.phones.len();
        let previous = next.offline.as_ref().map_or(0, |old| old.applied().count());
        let mut events = Vec::new();
        for (device, action) in home.applied().skip(previous) {
            if let Action::Ask(text) = action {
                let event = next.board.offline_ask(device, text);
                events.push(event);
            }
        }
        next.offline = Some(home);
        self.commit(next)?;
        if removed {
            self.changes.send(Arc::new(Value::Null)).ok();
        }
        for event in events {
            self.events.send(event).ok();
            self.push("inf:event", &json!({"type":"user_turn"}));
        }
        Ok(())
    }

    fn replay(
        &mut self,
        workspace: &str,
        phones: &mut [&mut Outbox],
        epoch: u64,
        now: u64,
    ) -> Result<()> {
        self.offline(workspace)?
            .replay(phones, epoch, now, |home| self.save_offline(home.clone()))
    }

    fn push(&mut self, channel: &str, payload: &Value) {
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
            meta.is_dir() && meta.permissions().mode().trailing_zeros() >= 6,
            "state requires a private directory (0700)"
        );
        let lock = File::open(dir)?;
        lock.try_lock().context("state already open")?;
        let path = dir.join("state.json");
        let data = match path.symlink_metadata() {
            Ok(meta) => {
                ensure!(
                    meta.is_file() && meta.permissions().mode().trailing_zeros() >= 6,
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
    pub fn update_offline<T>(&self, update: impl FnOnce(&mut Authority) -> Result<T>) -> Result<T> {
        self.lock()?.update_offline(&self.pin, update)
    }

    pub fn replay(&self, phones: &mut [&mut Outbox], epoch: u64, now: u64) -> Result<()> {
        self.lock()?.replay(&self.pin, phones, epoch, now)
    }

    pub fn invite(&self) -> Result<String> {
        let code = token()?;
        self.lock()?.invite = Some((
            digest(&SHA256, code.as_bytes()),
            Instant::now() + Duration::from_secs(300),
        ));
        Ok(crate::join_link(&[self.addr], &self.pin, &code))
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

impl Host {
    pub async fn serve(self, listener: TcpListener) -> Result<()> {
        ensure!(
            listener.local_addr()? == self.addr,
            "listener address mismatch"
        );
        let slots = Arc::new(Semaphore::new(64));
        loop {
            let permit = slots.clone().acquire_owned().await?;
            let (tcp, _) = listener.accept().await?;
            let backend = Companion {
                host: self.clone(),
                grant: None,
                _permit: Arc::new(permit),
            };
            tokio::spawn(serve_connection(tcp, self.tls.clone(), backend));
        }
    }

    fn pair(&self, pin: String, body: &Value) -> (StatusCode, Json<Value>) {
        let refuse = |status, reason| (status, Json(json!({"refused":reason})));
        let failed = refuse(StatusCode::INTERNAL_SERVER_ERROR, "unavailable");
        let Ok(mut inner) = self.lock() else {
            return failed;
        };
        let Some(pair) = crate::Pair::parse(body) else {
            return refuse(StatusCode::BAD_REQUEST, "malformed");
        };
        let crate::Pair {
            name,
            system,
            code,
            again,
        } = pair;
        let submitted = digest(&SHA256, code.as_bytes());
        let now = Instant::now();
        if let Some((used, expiry)) = &inner.used_invite {
            if now >= *expiry {
                inner.used_invite = None;
            } else if submitted.as_ref() == used.as_ref() {
                return refuse(StatusCode::GONE, "used");
            }
        }
        let Some((_, expiry)) = inner
            .invite
            .as_ref()
            .filter(|(active, _)| submitted.as_ref() == active.as_ref())
        else {
            return refuse(StatusCode::UNAUTHORIZED, "unknown");
        };
        if now >= *expiry {
            return refuse(StatusCode::GONE, "expired");
        }
        if inner.data.phones.contains_key(&pin) && !again {
            return refuse(StatusCode::CONFLICT, "paired");
        }
        let Ok(id) = token() else { return failed };
        let mut next = inner.data.clone();
        if let Some(home) = &mut next.offline {
            if let Some(old) = next.phones.get(&pin) {
                home.revoke(&old.id);
            }
            if home.enroll(&id, Grants::default()).is_err() {
                return failed;
            }
        }
        next.phones.insert(
            pin,
            Phone {
                id: id.clone(),
                name: name.clone(),
                system: system.clone(),
            },
        );
        inner.used_invite = inner.invite.take();
        if inner.commit(next).is_err() {
            return failed;
        }
        inner.changes.send(Arc::new(Value::Null)).ok();
        inner
            .events
            .send(json!({"paired":id,"name":name,"system":system}))
            .ok();
        (
            StatusCode::CREATED,
            Json(json!({"kind":"view","deviceId":self.pin})),
        )
    }
}

#[derive(Clone)]
struct Companion {
    host: Host,
    grant: Option<String>,
    _permit: Arc<tokio::sync::OwnedSemaphorePermit>,
}

impl Backend for Companion {
    type Changes = broadcast::Receiver<Arc<Value>>;

    fn host_pin(&self) -> &str {
        &self.host.pin
    }

    fn pair(&self, pin: String, body: Value) -> impl Future<Output = (u16, Value)> + Send {
        let (status, Json(reply)) = self.host.pair(pin, &body);
        ready((status.as_u16(), reply))
    }

    fn authorize(&mut self, pin: &str) -> impl Future<Output = Option<String>> + Send {
        ready(self.host.lock().ok().and_then(|inner| {
            let phone = inner.data.phones.get(pin)?;
            if self.grant.get_or_insert_with(|| phone.id.clone()) != &phone.id {
                return None;
            }
            Some(phone.system.clone())
        }))
    }

    fn subscribe(&self) -> Result<(Self::Changes, u64)> {
        let inner = self.host.lock()?;
        Ok((inner.changes.subscribe(), inner.seq))
    }

    async fn change(&mut self, _: String, changes: &mut Self::Changes) -> Result<Value> {
        Ok(changes.recv().await?.as_ref().clone())
    }

    fn invoke(
        &self,
        pin: String,
        _: u64,
        channel: String,
        args: Vec<Value>,
    ) -> impl Future<Output = Result<Value>> + Send {
        ready(self.host.lock().and_then(|mut inner| {
            let grant = self.grant.as_deref().context("removed")?;
            ensure!(
                inner.data.phones.get(&pin).is_some_and(|p| p.id == grant),
                "removed"
            );
            inner.invoke(grant, &self.host.pin, &channel, &args)
        }))
    }

    fn leave(&self, _: String) -> impl Future<Output = Result<()>> + Send {
        ready(
            self.host
                .lock()
                .and_then(|mut inner| inner.revoke(self.grant.as_deref().context("removed")?)),
        )
    }
}

#[path = "board.rs"]
mod board;
#[cfg(test)]
#[path = "tests.rs"]
mod tests;
