use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    io,
    net::SocketAddr,
    path::Path,
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use aws_lc_rs::rand::SecureRandom as _;
use orbist_mobile::Backend;
use orbist_protocol::{CrewStatus, LocalView, PhoneSystem, PhoneView};
use orbist_store::Scope;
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
                pending_cards: false,
                pending_board: false,
                pending_replies: VecDeque::new(),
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
    pending_cards: bool,
    pending_board: bool,
    pending_replies: VecDeque<(String, String)>,
    last_replies: HashMap<String, String>,
}

fn reply_snapshot(view: &LocalView) -> HashMap<String, String> {
    orbist_trace::skip!("Pure snapshot of landed crew replies for change detection");
    view.mates
        .iter()
        .flat_map(|mate| mate.crew.iter())
        .filter(|crew| crew.status == CrewStatus::Landed && !crew.note.is_empty())
        .map(|crew| (crew.task.clone(), crew.note.clone()))
        .collect()
}

fn changed_replies(view: &LocalView, previous: &HashMap<String, String>) -> Vec<(String, String)> {
    orbist_trace::skip!(
        "Pure diff of landed crew replies to avoid synthetic firstmate_reply events"
    );
    let mut replies = Vec::new();
    for mate in &view.mates {
        for crew in &mate.crew {
            if crew.status == CrewStatus::Landed
                && !crew.note.is_empty()
                && previous.get(&crew.task).map(String::as_str) != Some(crew.note.as_str())
            {
                replies.push((mate.id.clone(), crew.note.clone()));
            }
        }
    }
    replies
}

fn try_authorized(
    home: &orbist_fleet::Coordinator,
    pin: &str,
    node: Option<&str>,
    grant: Option<&str>,
) -> Result<Option<Phone>, orbist_fleet::ReplicaError> {
    orbist_trace::skip!("Checks phone grant and node identity against coordinator store");
    Ok(super::phone(home, pin)?.filter(|known| {
        grant.is_none_or(|id| id == known.grant)
            && known
                .node
                .as_deref()
                .zip(node)
                .is_none_or(|(held, seen)| held == seen)
    }))
}

pub(super) fn authorized(
    home: &orbist_fleet::Coordinator,
    pin: &str,
    node: Option<&str>,
    grant: Option<&str>,
) -> Option<Phone> {
    orbist_trace::skip!("Checks phone grant and node identity for push notifications");
    try_authorized(home, pin, node, grant).ok().flatten()
}

const STANDBY_ASKED_KEY: &str = "phone/standby-asked";
const STANDBY_TAKEOVER_ID_KEY: &str = "phone/takeover-id";

fn standby_handle(
    home: &mut orbist_fleet::Coordinator,
    _service: &mut crate::service::Service,
    phone: &Phone,
    channel: &str,
    args: &[Value],
) -> std::result::Result<Value, String> {
    orbist_trace::event!("phone.standby_ask", "channel": channel);
    match channel {
        "inf:standby:offer" => {
            if !args.is_empty() {
                return Err("invalid standby offer arguments".to_owned());
            }
            let (copy_at, _) = home.copy_status();
            let standby = home.standby_status();
            let home_name = standby
                .as_ref()
                .map(|s| s.active.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| home.identity().device_name.clone());
            let contact = if home.authority_generation().is_some() {
                "in-reach"
            } else {
                "lost"
            };
            let home_number = home.authority_generation().unwrap_or(1).max(1);
            let asked = home
                .lookup(Scope::Engine, STANDBY_ASKED_KEY)
                .map_err(|e| e.to_string())?
                .map(|record| record.value);
            Ok(json!({
                "copyAt": copy_at,
                "home": {
                    "name": home_name,
                    "contact": contact,
                    "heardAt": copy_at,
                    "slept": false,
                },
                "homeNumber": home_number,
                "copies": [],
                "ready": contact == "lost" && copy_at.is_some() && standby.is_some_and(|s| s.witness.is_none() && !s.contested && s.standby_behind==0),
                "asked": asked,
            }))
        }
        "inf:standby:take-over" | "inf:standby:takeover" => {
            let id = args
                .first()
                .and_then(|arg| arg["id"].as_str())
                .filter(|id| {
                    !id.is_empty()
                        && id.len() <= 64
                        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
                .ok_or_else(|| "invalid takeover request id".to_owned())?;
            let scope = super::pairing_id(&phone.pin, &phone.grant);
            let receipt_key = format!("phone/standby-takeover/{scope}/{id}");
            if let Some(existing) = home
                .lookup(Scope::Engine, &receipt_key)
                .map_err(|e| e.to_string())?
            {
                return Ok(existing.value);
            }
            if home.authority_generation().is_some() {
                return Ok(json!({
                    "state": "refused",
                    "text": format!("This computer still hears {}.", home.identity().device_name),
                }));
            }
            if home.copy_status().0.is_none() {
                return Ok(json!({
                    "state": "refused",
                    "text": "This computer does not hold a confirmed copy yet.",
                }));
            }
            let answer = match home.manual_takeover(true) {
                Ok(_) => json!({
                    "state": "started",
                    "text": "Taking over as home.",
                }),
                Err(error) => json!({
                    "state": "refused",
                    "text": error.to_string(),
                }),
            };
            if answer["state"] != "started" {
                return Ok(answer);
            }
            let changes = vec![
                super::put(receipt_key, &answer)?,
                super::put(STANDBY_ASKED_KEY.to_owned(), &answer)?,
                super::put(STANDBY_TAKEOVER_ID_KEY.to_owned(), &id)?,
            ];
            super::commit(home, &changes)?;
            Ok(answer)
        }
        _ => Err("unsupported".to_owned()),
    }
}

fn standby_routes(view: &LocalView) -> Value {
    orbist_trace::skip!("Routing metadata for paired phones contains private addresses and pins");
    let routes = view.fleet.standby.iter().flat_map(|s|&s.phone_routes).map(|(name,(pin,addresses))| {
        json!({"deviceId":pin,"name":name,"pin":pin,"listens":addresses})
    });
    Value::Array(routes.collect())
}

impl Backend for Session {
    type Changes = watch::Receiver<LocalView>;
    const FEATURES: &[&str] = &[
        "removal-notice",
        "phone-push",
        "phone-push-withdraw",
        "phone-push-fcm",
        "phone-diagnostics",
        "android-system",
        "phone-scene-level",
        "orbist-workspace-v1",
        "orbist-keyed-asks-v1",
        "standby-phone",
    ];
    const LIMIT: usize = 46 << 20;
    const SUPPORTS_STANDBY: bool = true;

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

    fn channels(&self) -> &'static [&'static str] {
        orbist_trace::skip!("Static list used for both welcome and request admission");
        channels::SERVED
    }

    fn welcome_extra(&self) -> Option<Value> {
        orbist_trace::skip!("Projects home number and standby routes into welcome");
        let view = self.shared.views.borrow();
        let home_number = view.fleet.authority.unwrap_or(1).max(1);
        let mut extra = serde_json::Map::new();
        extra.insert("homeNumber".into(), json!(home_number));
        if let Some(progress) = &view.fleet.home_move {
            extra.insert("homeMove".into(), json!(progress));
        }
        if let Some(takeover) = &view.fleet.takeover_id {
            extra.insert("takeOver".into(), json!(takeover));
        }
        extra.insert("standbys".into(), standby_routes(&view));
        Some(Value::Object(extra))
    }

    async fn standby_ask(
        &self,
        pin: String,
        channel: String,
        args: Vec<Value>,
    ) -> std::result::Result<Value, String> {
        orbist_trace::skip!(
            "Standby phone offer and takeover dispatch; transitions trace inside Coordinator"
        );
        let node = self.node.clone();
        let grant = self.grant.clone();
        ask(&self.shared.jobs, move |home, service| {
            let known = try_authorized(home, &pin, node.as_deref(), grant.as_deref())
                .map_err(|_| "unavailable".to_owned())?
                .ok_or_else(|| "removed".to_owned())?;
            standby_handle(home, service, &known, &channel, &args)
        })
        .await
        .map_err(|_| "unavailable".to_owned())?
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
                approve_identity: false,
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
                    "unavailable" => 503,
                    _ => 500,
                };
                (status, json!({"refused":reason}))
            }
        }
    }

    async fn authorize(&mut self, pin: &str) -> anyhow::Result<Option<String>> {
        orbist_trace::skip!("Connection upgrade and frame checks validate phone grant");
        let pin = pin.to_owned();
        let node = self.node.clone();
        let grant = self.grant.clone();
        let known = ask(&self.shared.jobs, move |home, _| {
            try_authorized(home, &pin, node.as_deref(), grant.as_deref())
        })
        .await??;
        let Some(known) = known else {
            return Ok(None);
        };
        self.phone_pin = Some(known.pin);
        self.grant = Some(known.grant);
        Ok(Some(
            match known.system {
                PhoneSystem::Android => "android",
                PhoneSystem::Ios => "ios",
            }
            .to_owned(),
        ))
    }

    async fn invoke(
        &self,
        pin: String,
        id: u64,
        channel: String,
        args: Vec<Value>,
    ) -> anyhow::Result<Value> {
        orbist_trace::skip!(
            "Forwards authorized phone channel invocation to coordinator job queue"
        );
        let node = self.node.clone();
        let grant = self.grant.clone();
        let key = format!("session-{}-{id}", self.nonce);
        ask(&self.shared.jobs, move |home, service| {
            try_authorized(home, &pin, node.as_deref(), grant.as_deref())
                .map_err(|_| "unavailable".to_owned())?
                .ok_or_else(|| "removed".to_owned())?;
            channels::invoke(home, service, &pin, &channel, &args, key)
        })
        .await?
        .map_err(anyhow::Error::msg)
    }

    async fn leave(&self, pin: String) -> anyhow::Result<()> {
        orbist_trace::skip!("Forwards authorized phone leave request to coordinator job queue");
        let node = self.node.clone();
        let grant = self.grant.clone();
        ask(&self.shared.jobs, move |home, _| {
            try_authorized(home, &pin, node.as_deref(), grant.as_deref())
                .map_err(|_| "unavailable".to_owned())?
                .ok_or_else(|| "removed".to_owned())?;
            super::remove(home, &pin)
        })
        .await?
        .map_err(anyhow::Error::msg)
    }

    async fn change(&mut self, pin: String, changes: &mut Self::Changes) -> anyhow::Result<Value> {
        orbist_trace::skip!("Forwards local view changes as phone push frames");
        loop {
            if self.pending_cards {
                let payload = self
                    .invoke(pin.clone(), 0, "inf:cards:list".to_owned(), vec![])
                    .await?;
                self.pending_cards = false;
                self.seq += 1;
                return Ok(
                    json!({"t":"push","seq":self.seq,"channel":"inf:cards","payload":payload}),
                );
            }
            if self.pending_board {
                let payload = self
                    .invoke(pin.clone(), 0, "inf:tasks:board".to_owned(), vec![])
                    .await?;
                self.pending_board = false;
                self.seq += 1;
                return Ok(
                    json!({"t":"push","seq":self.seq,"channel":"inf:tasks","payload":payload,"homeMove":changes.borrow().fleet.home_move,"standbys":standby_routes(&changes.borrow())}),
                );
            }
            if let Some((project_id, text)) = self.pending_replies.pop_front() {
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
                let view = changes.borrow_and_update();
                self.pending_replies
                    .extend(changed_replies(&view, &self.last_replies));
                self.last_replies = reply_snapshot(&view);
            }
            self.pending_cards = true;
            self.pending_board = true;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use orbist_domain::projects::NavigationTarget;
    use orbist_protocol::{CrewStatus, CrewView, MateView};

    fn empty_view() -> LocalView {
        LocalView {
            fleet: orbist_protocol::fleet::View::default(),
            cloud: None,
            selected: NavigationTarget::Global,
            mates: Vec::new(),
            cards: Vec::new(),
            notices: Vec::new(),
            runs: Vec::new(),
            approvals: Vec::new(),
            turns: Vec::new(),
            decisions: Vec::new(),
            logins: Vec::new(),
            machines: Vec::new(),
            sign_ins: Vec::new(),
            forge_sign_ins: Vec::new(),
            forge: None,
            pinned_notes: Vec::new(),
        }
    }

    #[tokio::test]
    async fn transient_notes_do_not_emit_firstmate_reply_and_coalesced_landed_emit_all() {
        let mut view = empty_view();
        view.mates.push(MateView {
            id: "global".to_owned(),
            name: "Global".to_owned(),
            target: NavigationTarget::Global,
            login_mode: String::default(),
            draft: None,
            history: vec![],
            crew: vec![
                CrewView {
                    review: None,
                    task: "t-work".to_owned(),
                    title: "work".to_owned(),
                    status: CrewStatus::Working,
                    note: "running tool...".to_owned(),
                    dependencies: Vec::new(),
                    ready: false,
                    tags: Vec::new(),
                    backlogged: false,
                    steps: Vec::new(),
                    copy_path: None,
                },
                CrewView {
                    review: None,
                    task: "t-ask".to_owned(),
                    title: "ask".to_owned(),
                    status: CrewStatus::Asking,
                    note: "Approve?".to_owned(),
                    dependencies: Vec::new(),
                    ready: false,
                    tags: Vec::new(),
                    backlogged: false,
                    steps: Vec::new(),
                    copy_path: None,
                },
                CrewView {
                    review: None,
                    task: "t-fail".to_owned(),
                    title: "fail".to_owned(),
                    status: CrewStatus::Failed,
                    note: "crashed".to_owned(),
                    dependencies: Vec::new(),
                    ready: false,
                    tags: Vec::new(),
                    backlogged: false,
                    steps: Vec::new(),
                    copy_path: None,
                },
            ],
        });
        assert!(
            reply_snapshot(&view).is_empty(),
            "transient Working/Asking/Failed notes must not be treated as replies"
        );
        assert_eq!(changed_replies(&view, &HashMap::new()), Vec::new());

        view.mates[0].crew.push(CrewView {
            review: None,
            task: "t-done-1".to_owned(),
            title: "done 1".to_owned(),
            status: CrewStatus::Landed,
            note: "First landed".to_owned(),
            dependencies: Vec::new(),
            ready: false,
            tags: Vec::new(),
            backlogged: false,
            steps: Vec::new(),
            copy_path: None,
        });
        view.mates[0].crew.push(CrewView {
            review: None,
            task: "t-done-2".to_owned(),
            title: "done 2".to_owned(),
            status: CrewStatus::Landed,
            note: "Second landed".to_owned(),
            dependencies: Vec::new(),
            ready: false,
            tags: Vec::new(),
            backlogged: false,
            steps: Vec::new(),
            copy_path: None,
        });
        assert_eq!(
            changed_replies(&view, &HashMap::new()),
            vec![
                ("global".to_owned(), "First landed".to_owned()),
                ("global".to_owned(), "Second landed".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn change_preserves_pending_cards_and_board_across_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let (mut home, mut service) = crate::service::tests::open(dir.path());
        service.open_door(super::super::Door {
            address: "127.0.0.1:0".parse().unwrap(),
            advertised: Vec::new(),
            pin: "host-pin".to_owned(),
            announce: false,
            announced: None,
        });
        super::super::save(
            &mut home,
            &Phone {
                pin: "p1".to_owned(),
                grant: "g1".to_owned(),
                name: "Pocket".to_owned(),
                system: PhoneSystem::Ios,
                node: None,
                push: None,
                approve_identity: false,
            },
        )
        .unwrap();

        let (tx, mut rx) = watch::channel(empty_view());
        let (jobs_tx, mut jobs_rx) = mpsc::channel::<Job>(8);
        let shared = Shared {
            jobs: jobs_tx,
            views: rx.clone(),
            whois: Arc::new(|_| Box::pin(async { None })),
        };
        let mut session = Session {
            shared,
            pin: "host-pin".to_owned(),
            node: None,
            _slot: Arc::new(
                Arc::new(Semaphore::new(1))
                    .try_acquire_owned()
                    .expect("permit"),
            ),
            nonce: 1,
            grant: Some("g1".to_owned()),
            phone_pin: Some("p1".to_owned()),
            seq: 0,
            pending_cards: false,
            pending_board: false,
            pending_replies: VecDeque::new(),
            last_replies: HashMap::new(),
        };

        tx.send(empty_view()).unwrap();

        {
            let mut change_fut = Box::pin(session.change("p1".to_owned(), &mut rx));
            tokio::select! {
                _ = &mut change_fut => panic!("change should await job"),
                job = jobs_rx.recv() => {
                    assert!(job.is_some());
                }
            }
        }
        assert_eq!(session.seq, 0);

        let cards_frame = {
            let mut change_fut = Box::pin(session.change("p1".to_owned(), &mut rx));
            loop {
                tokio::select! {
                    res = &mut change_fut => break res.unwrap(),
                    Some(job) = jobs_rx.recv() => job(&mut home, &mut service),
                }
            }
        };
        assert_eq!(cards_frame["channel"], "inf:cards");
        assert_eq!(cards_frame["seq"], 1);

        {
            let mut change_fut = Box::pin(session.change("p1".to_owned(), &mut rx));
            tokio::select! {
                _ = &mut change_fut => panic!("change should await job"),
                job = jobs_rx.recv() => {
                    assert!(job.is_some());
                }
            }
        }
        assert_eq!(session.seq, 1);

        let board_frame = {
            let mut change_fut = Box::pin(session.change("p1".to_owned(), &mut rx));
            loop {
                tokio::select! {
                    res = &mut change_fut => break res.unwrap(),
                    Some(job) = jobs_rx.recv() => job(&mut home, &mut service),
                }
            }
        };
        assert_eq!(board_frame["channel"], "inf:tasks");
        assert_eq!(board_frame["seq"], 2);
    }

    #[allow(clippy::too_many_lines)]
    #[tokio::test]
    async fn closed_job_queue_refuses_http_handshake_with_503_and_unknown_with_401() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio_rustls::rustls::{
            ClientConfig, DigitallySignedStruct, SignatureScheme,
            client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
            crypto::{aws_lc_rs as rustls_crypto, verify_tls13_signature},
            pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
            version::TLS13,
        };

        #[derive(Debug)]
        struct AcceptAny;
        impl ServerCertVerifier for AcceptAny {
            fn verify_server_cert(
                &self,
                _: &CertificateDer<'_>,
                _: &[CertificateDer<'_>],
                _: &ServerName<'_>,
                _: &[u8],
                _: UnixTime,
            ) -> Result<ServerCertVerified, tokio_rustls::rustls::Error> {
                Ok(ServerCertVerified::assertion())
            }
            fn verify_tls12_signature(
                &self,
                _: &[u8],
                _: &CertificateDer<'_>,
                _: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, tokio_rustls::rustls::Error> {
                Err(tokio_rustls::rustls::Error::General("tls13".into()))
            }
            fn verify_tls13_signature(
                &self,
                message: &[u8],
                cert: &CertificateDer<'_>,
                sig: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, tokio_rustls::rustls::Error> {
                let algs = rustls_crypto::default_provider().signature_verification_algorithms;
                verify_tls13_signature(message, cert, sig, &algs)
            }
            fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
                rustls_crypto::default_provider()
                    .signature_verification_algorithms
                    .supported_schemes()
            }
        }

        async fn handshake_status(addr: SocketAddr, client_cfg: Arc<ClientConfig>) -> String {
            let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
            let connector = tokio_rustls::TlsConnector::from(client_cfg);
            let mut tls = connector
                .connect(ServerName::try_from("localhost").unwrap(), tcp)
                .await
                .unwrap();
            let req = concat!(
                "GET /connection HTTP/1.1\r\n",
                "Host: localhost\r\n",
                "Upgrade: websocket\r\n",
                "Connection: Upgrade\r\n",
                "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n",
                "Sec-WebSocket-Version: 13\r\n\r\n",
            );
            tls.write_all(req.as_bytes()).await.unwrap();
            let mut buf = [0u8; 512];
            let n = tls.read(&mut buf).await.unwrap();
            String::from_utf8_lossy(&buf[..n])
                .lines()
                .next()
                .unwrap_or("")
                .to_owned()
        }

        let dir = tempfile::tempdir().unwrap();
        let (acceptor, pin) = tls::load(dir.path()).unwrap();
        let (home, mut service) = crate::service::tests::open(dir.path());
        let (_tx, rx) = watch::channel(empty_view());

        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let cert = rcgen::CertificateParams::new(vec!["phone".to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let client_cfg = Arc::new(
            ClientConfig::builder_with_provider(Arc::new(rustls_crypto::default_provider()))
                .with_protocol_versions(&[&TLS13])
                .unwrap()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAny))
                .with_client_auth_cert(
                    vec![cert.der().clone()],
                    PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der())),
                )
                .unwrap(),
        );

        let (jobs_tx, jobs_rx) = mpsc::channel::<Job>(4);
        drop(jobs_rx);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let session = Session {
            shared: Shared {
                jobs: jobs_tx,
                views: rx.clone(),
                whois: Arc::new(|_| Box::pin(async { None })),
            },
            pin: pin.clone(),
            node: None,
            _slot: Arc::new(Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap()),
            nonce: 1,
            grant: None,
            phone_pin: None,
            seq: 0,
            pending_cards: false,
            pending_board: false,
            pending_replies: VecDeque::new(),
            last_replies: HashMap::new(),
        };
        let accept_closed = tokio::spawn({
            let acceptor = acceptor.clone();
            async move {
                let (stream, _) = listener.accept().await.unwrap();
                orbist_mobile::serve_connection(stream, acceptor, session).await;
            }
        });
        let status_503 = handshake_status(addr, Arc::clone(&client_cfg)).await;
        accept_closed.await.unwrap();
        assert!(
            status_503.starts_with("HTTP/1.1 503"),
            "expected 503 on closed job queue, got {status_503:?}"
        );

        let (jobs_tx, mut jobs_rx) = mpsc::channel::<Job>(4);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let session = Session {
            shared: Shared {
                jobs: jobs_tx,
                views: rx,
                whois: Arc::new(|_| Box::pin(async { None })),
            },
            pin,
            node: None,
            _slot: Arc::new(Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap()),
            nonce: 2,
            grant: None,
            phone_pin: None,
            seq: 0,
            pending_cards: false,
            pending_board: false,
            pending_replies: VecDeque::new(),
            last_replies: HashMap::new(),
        };
        let mut home = home;
        let accept_unknown = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            orbist_mobile::serve_connection(stream, acceptor, session).await;
        });
        let status_401 = {
            let mut req = Box::pin(handshake_status(addr, client_cfg));
            loop {
                tokio::select! {
                    res = &mut req => break res,
                    Some(job) = jobs_rx.recv() => job(&mut home, &mut service),
                }
            }
        };
        accept_unknown.await.unwrap();
        assert!(
            status_401.starts_with("HTTP/1.1 401"),
            "expected 401 for unknown credential, got {status_401:?}"
        );
    }
}
