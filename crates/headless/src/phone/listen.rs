use std::{
    collections::HashMap, future::Future, io, net::SocketAddr, path::Path, pin::Pin, sync::Arc,
    time::Duration,
};

use aws_lc_rs::rand::SecureRandom as _;
use orbist_mobile::Backend;
use orbist_protocol::{LocalView, PhoneSystem, PhoneView};
use serde_json::{Value, json};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, mpsc, oneshot, watch},
};
use tokio_rustls::TlsAcceptor;

use super::{Job, Phone, Posting, channels, push, tls, view_of};

pub(crate) type Whois =
    Arc<dyn Fn(SocketAddr) -> Pin<Box<dyn Future<Output = Option<String>> + Send>> + Send + Sync>;

const QUEUE: usize = 16;
const CONNECTIONS: usize = 64;
const REFRESH: Duration = Duration::from_secs(2);

#[derive(Clone)]
struct Shared {
    jobs: mpsc::Sender<Job>,
    views: watch::Receiver<LocalView>,
    whois: Whois,
}

pub(crate) struct Started {
    pub jobs: mpsc::Receiver<Job>,
    pub address: SocketAddr,
    pub pin: String,
}

pub(crate) async fn start(
    directory: &Path,
    address: SocketAddr,
    views: watch::Receiver<LocalView>,
    whois: Whois,
    relay: Option<Posting>,
) -> io::Result<Started> {
    let (acceptor, pin) = tls::load(directory)?;
    let listener = TcpListener::bind(address).await.map_err(|source| {
        orbist_trace::event!("phone.bind_failed", "address": address.to_string(), "kind": format!("{:?}", source.kind()));
        io::Error::other(crate::run::RunError::Listen {
            address,
            option: "--phone-listen",
            source,
        })
    })?;
    let address = listener.local_addr()?;
    let (jobs, received) = mpsc::channel(QUEUE);
    let shared = Shared { jobs, views, whois };
    if let Some(relay) = relay {
        tokio::spawn(push::notify(
            shared.jobs.clone(),
            shared.views.clone(),
            relay,
        ));
    }
    tokio::spawn(accept(listener, acceptor, shared, pin.clone()));
    Ok(Started {
        jobs: received,
        address,
        pin,
    })
}

async fn accept(listener: TcpListener, acceptor: TlsAcceptor, shared: Shared, pin: String) {
    let slots = Arc::new(Semaphore::new(CONNECTIONS));
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = shared.jobs.closed() => return,
        };
        let Ok((stream, peer)) = accepted else {
            tokio::time::sleep(REFRESH).await;
            continue;
        };
        let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else {
            continue;
        };
        let (acceptor, shared) = (acceptor.clone(), shared.clone());
        let pin = pin.clone();
        tokio::spawn(async move {
            let Ok(node) =
                tokio::time::timeout(Duration::from_secs(10), (shared.whois)(peer)).await
            else {
                return;
            };
            let mut session = [0; 16];
            if aws_lc_rs::rand::SystemRandom::new()
                .fill(&mut session)
                .is_err()
            {
                return;
            }
            let last_replies = reply_snapshot(&shared.views.borrow());
            let backend = Session {
                grant: None,
                phone_pin: None,
                nonce: u128::from_be_bytes(session),
                shared,
                pin,
                node,
                _slot: Arc::new(slot),
                seq: 0,
                pending_board: false,
                pending_reply: None,
                last_replies,
            };
            orbist_trace::event!("phone.connected");
            orbist_mobile::serve_connection(stream, acceptor, backend).await;
            orbist_trace::event!("phone.disconnected");
        });
    }
}

pub(crate) async fn ask<T: Send + 'static>(
    jobs: &mpsc::Sender<Job>,
    job: impl FnOnce(&mut orbist_fleet::Coordinator, &mut crate::service::Service) -> T + Send + 'static,
) -> io::Result<T> {
    let (done, answered) = oneshot::channel();
    let job: Job = Box::new(move |home, service| {
        done.send(job(home, service)).ok();
    });
    let gone = || io::Error::from(io::ErrorKind::BrokenPipe);
    jobs.send(job).await.map_err(|_| gone())?;
    answered.await.map_err(|_| gone())
}

#[derive(Clone)]
struct Session {
    shared: Shared,
    pin: String,
    node: Option<String>,
    _slot: Arc<tokio::sync::OwnedSemaphorePermit>,
    nonce: u128,
    grant: Option<String>,
    phone_pin: Option<String>,
    seq: u64,
    pending_board: bool,
    pending_reply: Option<(String, String)>,
    last_replies: HashMap<String, String>,
}

fn reply_snapshot(view: &LocalView) -> HashMap<String, String> {
    orbist_trace::skip!("Pure snapshot of non-empty crew replies for change detection");
    view.mates
        .iter()
        .flat_map(|mate| mate.crew.iter())
        .filter(|crew| !crew.note.is_empty())
        .map(|crew| (crew.task.clone(), crew.note.clone()))
        .collect()
}

fn changed_reply(view: &LocalView, previous: &HashMap<String, String>) -> Option<(String, String)> {
    orbist_trace::skip!("Pure diff of crew replies to avoid synthetic firstmate_reply events");
    for mate in &view.mates {
        for crew in &mate.crew {
            if !crew.note.is_empty()
                && previous.get(&crew.task).map(String::as_str) != Some(crew.note.as_str())
            {
                return Some((mate.id.clone(), crew.note.clone()));
            }
        }
    }
    None
}

fn authorized(
    home: &orbist_fleet::Coordinator,
    pin: &str,
    node: Option<&str>,
    grant: Option<&str>,
) -> Option<Phone> {
    super::phone(home, pin).ok().flatten().filter(|known| {
        grant.is_none_or(|id| id == known.grant)
            && known
                .node
                .as_deref()
                .zip(node)
                .is_none_or(|(held, seen)| held == seen)
    })
}

impl Backend for Session {
    type Changes = watch::Receiver<LocalView>;
    const FEATURES: &[&str] = &[
        "removal-notice",
        "phone-push",
        "phone-push-withdraw",
        "phone-push-fcm",
        "orbist-workspace-v1",
        "orbist-keyed-asks-v1",
    ];
    const LIMIT: usize = 46 << 20;

    fn subscribe(&self) -> anyhow::Result<(Self::Changes, u64)> {
        Ok((self.shared.views.clone(), 0))
    }

    fn host_pin(&self) -> &str {
        &self.pin
    }

    fn pairing_id(&self) -> Option<String> {
        orbist_trace::skip!("Pure domain-separated digest of authorized phone grant");
        let phone_pin = self.phone_pin.as_deref()?;
        let grant = self.grant.as_deref()?;
        Some(super::pairing_id(phone_pin, grant))
    }

    async fn pair(&self, pin: String, body: Value) -> (u16, Value) {
        let node = self.node.clone();
        let result = ask(&self.shared.jobs, move |home, _| {
            let pair = orbist_mobile::Pair::parse(&body).ok_or("malformed")?;
            let joined = Phone {
                pin,
                grant: super::hashed(&pair.code),
                name: pair.name.chars().take(64).collect(),
                system: if pair.system == "ios" {
                    PhoneSystem::Ios
                } else {
                    PhoneSystem::Android
                },
                node,
                push: None,
            };
            super::join(home, &pair.code, &joined, pair.again)
        })
        .await
        .unwrap_or(Err("unavailable"));
        orbist_trace::event!("phone.pair", "success": result.is_ok());
        match result {
            Ok(()) => (201, json!({"kind":"view","deviceId":self.pin})),
            Err(reason) => {
                let status = match reason {
                    "unknown" => 401,
                    "expired" => 410,
                    "paired" => 409,
                    "malformed" => 400,
                    _ => 500,
                };
                (status, json!({"refused":reason}))
            }
        }
    }

    async fn authorize(&mut self, pin: &str) -> Option<String> {
        orbist_trace::skip!("Connection upgrade and frame checks validate phone grant");
        let pin = pin.to_owned();
        let node = self.node.clone();
        let grant = self.grant.clone();
        let known = ask(&self.shared.jobs, move |home, _| {
            authorized(home, &pin, node.as_deref(), grant.as_deref())
        })
        .await
        .ok()
        .flatten()?;
        self.phone_pin = Some(known.pin);
        self.grant = Some(known.grant);
        Some(
            match known.system {
                PhoneSystem::Android => "android",
                PhoneSystem::Ios => "ios",
            }
            .to_owned(),
        )
    }

    async fn invoke(
        &self,
        pin: String,
        id: u64,
        channel: String,
        args: Vec<Value>,
    ) -> anyhow::Result<Value> {
        let node = self.node.clone();
        let grant = self.grant.clone();
        let key = format!("session-{}-{id}", self.nonce);
        ask(&self.shared.jobs, move |home, service| {
            authorized(home, &pin, node.as_deref(), grant.as_deref()).ok_or("removed")?;
            channels::invoke(home, service, &pin, &channel, &args, key)
        })
        .await?
        .map_err(anyhow::Error::msg)
    }

    async fn leave(&self, pin: String) -> anyhow::Result<()> {
        let node = self.node.clone();
        let grant = self.grant.clone();
        ask(&self.shared.jobs, move |home, _| {
            authorized(home, &pin, node.as_deref(), grant.as_deref()).ok_or("removed")?;
            super::remove(home, &pin)
        })
        .await?
        .map_err(anyhow::Error::msg)
    }

    async fn change(&mut self, pin: String, changes: &mut Self::Changes) -> anyhow::Result<Value> {
        orbist_trace::skip!("Forwards local view changes as phone push frames");
        if self.pending_board {
            self.pending_board = false;
            let payload = self
                .invoke(pin, 0, "inf:tasks:board".to_owned(), vec![])
                .await?;
            self.seq += 1;
            return Ok(json!({"t":"push","seq":self.seq,"channel":"inf:tasks","payload":payload}));
        }
        if let Some((project_id, text)) = self.pending_reply.take() {
            self.seq += 1;
            return Ok(json!({
                "t": "push",
                "seq": self.seq,
                "channel": "inf:event",
                "payload": {"type": "firstmate_reply", "projectId": project_id, "text": text}
            }));
        }
        match tokio::time::timeout(REFRESH, changes.changed()).await {
            Err(_) => return Ok(Value::Null),
            Ok(update) => update?,
        }
        {
            let view = changes.borrow();
            self.pending_reply = changed_reply(&view, &self.last_replies);
            self.last_replies = reply_snapshot(&view);
        }
        self.pending_board = true;
        let payload = self
            .invoke(pin, 0, "inf:cards:list".to_owned(), vec![])
            .await?;
        self.seq += 1;
        Ok(json!({"t":"push","seq":self.seq,"channel":"inf:cards","payload":payload}))
    }
}

pub(crate) async fn current(
    jobs: &mpsc::Sender<Job>,
) -> io::Result<(Vec<super::Phone>, PhoneView)> {
    ask(jobs, |home, _| {
        let phones = super::phones(home).map_err(io::Error::other)?;
        let view = view_of(home, None).map_err(io::Error::other)?;
        Ok((phones, view))
    })
    .await?
}
