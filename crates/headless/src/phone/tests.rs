#![cfg(unix)]

use std::{
    fs,
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    os::unix::fs::PermissionsExt as _,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, Ordering},
    },
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent};
use orbist_domain::projects::NavigationTarget;
use orbist_engine::execution::Programs;
use orbist_protocol::{
    CrewStatus, LocalReply, LocalRequest, PHONE_VERSION, PhoneRefusal, PhoneReply, PhoneRequest,
    PhoneSystem, PhoneView, Photo, PushEnvironment, PushPayload, PushRegistration, PushService,
    RelayPost,
};
use rustls::{
    ClientConfig, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{aws_lc_rs, verify_tls13_signature},
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    version::TLS13,
};
use tokio::net::TcpStream;
use tokio_rustls::{TlsConnector, client::TlsStream};

use super::{
    advertised,
    nearby::{HINT, SERVICE},
    push::{Relay, RelayPath, open},
    relay::{Hosted, relay_url},
    tls,
};
use crate::{
    local::{call, read_within, write},
    testing::Embedded,
};

#[derive(Default)]
struct Recording {
    posts: Mutex<Vec<(RelayPath, RelayPost)>>,
    status: AtomicU16,
}

impl Relay for Recording {
    fn post(&self, path: RelayPath, post: &RelayPost) -> u16 {
        self.posts.lock().unwrap().push((path, post.clone()));
        match self.status.load(Ordering::SeqCst) {
            0 => 204,
            status => status,
        }
    }
}

struct Home {
    folder: tempfile::TempDir,
    _service: Embedded,
    address: SocketAddr,
    node: Arc<Mutex<Option<String>>>,
    relay: Arc<Recording>,
}

impl Home {
    fn start(agent: Option<&str>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let programs = agent.map_or_else(Programs::none, |body| {
            let bin = folder.path().join("bin");
            fs::create_dir_all(&bin).unwrap();
            let program = bin.join("claude");
            let script = format!("#!/bin/sh\n[ \"$1\" = --version ] && echo 9.9 && exit 0\n{body}");
            fs::write(&program, script).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            Programs::confined(bin.into_os_string(), folder.path())
        });
        let node = Arc::new(Mutex::new(None));
        let seen = Arc::clone(&node);
        let relay = Arc::new(Recording::default());
        let (service, address) = Embedded::start_with_phone(
            &folder.path().join("state"),
            programs,
            Arc::new(move |_| {
                let node = seen.lock().unwrap().clone();
                Box::pin(async move { node })
            }),
            Some(relay.clone()),
        )
        .unwrap();
        Self {
            folder,
            _service: service,
            address,
            node,
            relay,
        }
    }

    fn state(&self) -> PathBuf {
        self.folder.path().join("state")
    }

    async fn local(&self, request: LocalRequest) -> LocalReply {
        call(&self.state(), &request).await.unwrap()
    }

    async fn link(&self) -> (String, String) {
        let LocalReply::Output(output) = self.local(LocalRequest::InvitePhone).await else {
            panic!("no link");
        };
        let link = output["link"].as_str().unwrap().to_owned();
        assert!(link.starts_with("orbist://join?v=1&"), "{link}");
        assert!(link.ends_with(&format!("&addr={}", self.address)), "{link}");
        let part = |name: &str| {
            link.split(['?', '&'])
                .find_map(|part| part.strip_prefix(name))
                .unwrap()
                .to_owned()
        };
        (part("pin="), part("code="))
    }

    fn posts(&self) -> Vec<(RelayPath, RelayPost)> {
        self.relay.posts.lock().unwrap().clone()
    }
}

#[derive(Debug)]
struct Pinned(String);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if tls::pin(end_entity).ok().as_ref() == Some(&self.0) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("another pin".to_owned()))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.3 only".to_owned()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = aws_lc_rs::default_provider().signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signature, &algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

struct Handset {
    certificate: CertificateDer<'static>,
    key: Vec<u8>,
}

struct Line(TlsStream<TcpStream>);

impl Line {
    async fn send(&mut self, request: &PhoneRequest) {
        write(&mut self.0, request).await.unwrap();
    }

    async fn receive(&mut self) -> PhoneReply {
        let answered = read_within(&mut self.0, 1 << 20);
        tokio::time::timeout(Duration::from_secs(20), answered)
            .await
            .unwrap()
            .unwrap()
    }

    async fn ask(&mut self, request: PhoneRequest) -> PhoneReply {
        self.send(&request).await;
        self.receive().await
    }

    async fn view(&mut self) -> PhoneView {
        match self.ask(PhoneRequest::View { project: None }).await {
            PhoneReply::View(view) => *view,
            other => panic!("{other:?}"),
        }
    }

    async fn until(&mut self, ready: impl Fn(&PhoneView) -> bool) -> PhoneView {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let view = self.view().await;
            if ready(&view) {
                return view;
            }
            assert!(Instant::now() < deadline, "{view:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

impl Handset {
    fn new() -> Self {
        let made = rcgen::generate_simple_self_signed(vec!["phone".to_owned()]).unwrap();
        Self {
            certificate: made.cert.der().clone(),
            key: made.signing_key.serialize_der(),
        }
    }

    async fn dial(&self, address: SocketAddr, pin: &str) -> std::io::Result<Line> {
        let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_protocol_versions(&[&TLS13])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned(pin.to_owned())))
            .with_client_auth_cert(
                vec![self.certificate.clone()],
                PrivateKeyDer::from(PrivatePkcs8KeyDer::from(self.key.clone())),
            )
            .unwrap();
        let stream = TcpStream::connect(address).await?;
        let name = ServerName::try_from("orbist.home").unwrap();
        let stream = TlsConnector::from(Arc::new(config))
            .connect(name, stream)
            .await?;
        Ok(Line(stream))
    }

    async fn greet(&self, home: &Home, pin: &str, first: PhoneRequest) -> (Line, PhoneReply) {
        let mut line = self.dial(home.address, pin).await.unwrap();
        let reply = line.ask(first).await;
        (line, reply)
    }

    async fn joined(&self, home: &Home) -> Line {
        let (pin, code) = home.link().await;
        let (line, reply) = self.greet(home, &pin, join(&code)).await;
        assert!(matches!(reply, PhoneReply::Welcome { .. }), "{reply:?}");
        line
    }
}

fn join(code: &str) -> PhoneRequest {
    PhoneRequest::Join {
        version: PHONE_VERSION,
        code: code.to_owned(),
        name: "Pocket".to_owned(),
        system: PhoneSystem::Android,
    }
}

const HELLO: PhoneRequest = PhoneRequest::Hello {
    version: PHONE_VERSION,
};

fn refused_as(reply: &PhoneReply, expected: PhoneRefusal) {
    assert!(
        matches!(reply, PhoneReply::Refused { code, .. } if *code == expected),
        "{reply:?}"
    );
}

fn message(key: &str, text: &str, photos: Vec<Photo>) -> PhoneRequest {
    PhoneRequest::Message {
        key: key.to_owned(),
        target: NavigationTarget::Global,
        text: text.to_owned(),
        photos,
    }
}

fn status(view: &PhoneView, task: &str) -> Option<CrewStatus> {
    view.tasks
        .iter()
        .find(|held| held.task == task)
        .map(|held| held.status)
}

#[tokio::test]
async fn the_listener_opens_for_the_first_invite_and_a_revoked_invite_cannot_join() {
    let folder = tempfile::tempdir().unwrap();
    let state = folder.path().join("state");
    let _service = Embedded::start(&state, Programs::none()).unwrap();

    let invited = call(&state, &LocalRequest::InvitePhone).await.unwrap();
    let LocalReply::Output(output) = invited else {
        panic!("{invited:?}");
    };
    let link = output["link"].as_str().unwrap();
    assert!(output["expires"].as_u64().unwrap() > 0);
    let part = |name: &str| {
        link.split(['?', '&'])
            .find_map(|part| part.strip_prefix(name))
            .unwrap()
    };
    let address: SocketAddr = part("addr=").parse().unwrap();

    let revoked = call(&state, &LocalRequest::RevokeInvites).await.unwrap();
    assert_eq!(revoked, LocalReply::Done);
    let mut guest = Handset::new().dial(address, part("pin=")).await.unwrap();
    refused_as(&guest.ask(join(part("code="))).await, PhoneRefusal::Invite);
}

async fn found_nearby(hint: String) -> SocketAddr {
    tokio::task::spawn_blocking(move || {
        let browser = ServiceDaemon::new().unwrap();
        browser.enable_interface(IfKind::LoopbackV4).unwrap();
        let found = browser.browse(SERVICE).unwrap();
        let until = Instant::now() + Duration::from_secs(90);
        loop {
            let event = found
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .expect("an announcement");
            if let ServiceEvent::ServiceResolved(service) = event
                && service.get_property_val_str("id") == Some(&hint)
                && let Some(ip) = service.get_addresses_v4().into_iter().next()
            {
                browser.shutdown().unwrap();
                return SocketAddr::from((ip, service.get_port()));
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_phone_finds_the_computer_nearby_or_by_address_and_still_needs_the_link() {
    let home = Home::start(None);
    let (pin, code) = home.link().await;

    let nearby = found_nearby(pin[..HINT].to_owned()).await;
    assert_eq!(nearby, home.address);
    let typed: SocketAddr = nearby.to_string().parse().unwrap();
    assert!(Handset::new().dial(typed, "not-the-pin").await.is_err());
    let mut phone = Handset::new().dial(typed, &pin).await.unwrap();
    let welcomed = phone.ask(join(&code)).await;
    assert!(
        matches!(welcomed, PhoneReply::Welcome { .. }),
        "{welcomed:?}"
    );
}

fn fake_relay(answer: &'static str) -> (String, std::thread::JoinHandle<(String, RelayPost)>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let served = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let request = line.trim_end().to_owned();
        let mut length = 0;
        while line != "\r\n" {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let reply = format!("HTTP/1.1 {answer}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
        reader.get_mut().write_all(reply.as_bytes()).unwrap();
        (request, serde_json::from_slice(&body).unwrap())
    });
    (base, served)
}

#[test]
fn the_relay_client_posts_over_http_and_reports_the_status() {
    let post = RelayPost {
        service: PushService::Fcm,
        token: "push-address".to_owned(),
        environment: PushEnvironment::Production,
        grant: "grant".to_owned(),
        sealed: "sealed".to_owned(),
    };
    for (path, answer, status, line) in [
        (
            RelayPath::Push,
            "202 Accepted",
            202,
            "POST /v1/push HTTP/1.1",
        ),
        (
            RelayPath::Withdraw,
            "410 Gone",
            410,
            "POST /v1/withdraw HTTP/1.1",
        ),
        (
            RelayPath::Push,
            "307 Temporary Redirect\r\nlocation: http://127.0.0.1:1/",
            307,
            "POST /v1/push HTTP/1.1",
        ),
    ] {
        let (base, served) = fake_relay(answer);
        let relay = Hosted::new(&relay_url(&format!("{base}/")).unwrap());
        assert_eq!(relay.post(path, &post), status);
        assert_eq!(served.join().unwrap(), (line.to_owned(), post.clone()));
    }
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    assert_eq!(Hosted::new(&base).post(RelayPath::Push, &post), 0);
    assert!(relay_url("http://relay.example").is_err());
    assert!(relay_url("http://127.0.0.1.example:80").is_err());
}

#[test]
fn a_listener_on_every_interface_lists_each_address_a_phone_can_reach() {
    let v4 = |a, b, c, d| IpAddr::from(Ipv4Addr::new(a, b, c, d));
    let interfaces = [
        ("lo", v4(127, 0, 0, 1)),
        ("eth0", v4(192, 168, 1, 4)),
        ("wlan0", v4(10, 0, 0, 7)),
        ("tailscale0", v4(100, 64, 0, 3)),
        ("docker0", v4(172, 17, 0, 1)),
        ("br-1a2b", v4(172, 18, 0, 1)),
        ("veth9f", v4(172, 19, 0, 1)),
        ("virbr0", v4(192, 168, 122, 1)),
        ("eth1", v4(169, 254, 3, 9)),
    ]
    .map(|(name, ip)| (name.to_owned(), ip));
    let bound: SocketAddr = "0.0.0.0:47624".parse().unwrap();

    let found: Vec<String> = advertised(bound, v4(100, 64, 0, 3), interfaces.to_vec())
        .iter()
        .map(ToString::to_string)
        .collect();

    assert_eq!(
        found,
        ["100.64.0.3:47624", "192.168.1.4:47624", "10.0.0.7:47624"]
    );
    let chosen: SocketAddr = "192.168.1.4:5".parse().unwrap();
    assert_eq!(
        advertised(chosen, v4(100, 64, 0, 3), interfaces.to_vec()),
        [chosen]
    );
}

#[tokio::test]
async fn a_phone_joins_once_and_only_over_pinned_trust() {
    let home = Home::start(None);
    let handset = Handset::new();
    let (pin, code) = home.link().await;
    *home.node.lock().unwrap() = Some("node-phone".to_owned());

    let wrong = handset.dial(home.address, "not-the-pin").await;
    assert!(wrong.is_err());
    let (_, unknown) = handset.greet(&home, &pin, HELLO).await;
    refused_as(&unknown, PhoneRefusal::Unpaired);
    let old = PhoneRequest::Hello { version: 0 };
    let (_, outdated) = handset.greet(&home, &pin, old).await;
    refused_as(&outdated, PhoneRefusal::Update);
    let (_, welcomed) = handset.greet(&home, &pin, join(&code)).await;
    assert!(
        matches!(welcomed, PhoneReply::Welcome { .. }),
        "{welcomed:?}"
    );
    let (_, spent) = Handset::new().greet(&home, &pin, join(&code)).await;
    refused_as(&spent, PhoneRefusal::Invite);
    let (_, back) = handset.greet(&home, &pin, HELLO).await;
    assert!(matches!(back, PhoneReply::Welcome { .. }), "{back:?}");

    *home.node.lock().unwrap() = Some("node-impostor".to_owned());
    let (_, moved) = handset.greet(&home, &pin, HELLO).await;
    refused_as(&moved, PhoneRefusal::Unpaired);
    *home.node.lock().unwrap() = None;
    let (mut line, lan) = handset.greet(&home, &pin, HELLO).await;
    assert!(matches!(lan, PhoneReply::Welcome { .. }), "{lan:?}");

    let device = tls::pin(&handset.certificate).unwrap();
    let removed = home.local(LocalRequest::RemovePhone { device }).await;
    assert_eq!(removed, LocalReply::Done);
    let gone = line.ask(PhoneRequest::View { project: None }).await;
    refused_as(&gone, PhoneRefusal::Unpaired);
}

#[tokio::test]
async fn phone_changes_apply_once_and_drive_the_run() {
    let home = Home::start(Some("read line\nexec /bin/sleep 30\n"));
    let handset = Handset::new();
    let mut line = handset.joined(&home).await;
    let (mut watching, _) = {
        let (pin, _) = home.link().await;
        handset.greet(&home, &pin, HELLO).await
    };
    watching.send(&PhoneRequest::Watch { project: None }).await;
    assert!(matches!(watching.receive().await, PhoneReply::View(_)));

    let photo = Photo {
        data: STANDARD.encode([0xff, 0xd8, 0xff, 0xe0, 1, 2, 3]),
    };
    let sent = message("one", "publish the notes", vec![photo]);
    let PhoneReply::Accepted { task } = line.ask(sent.clone()).await else {
        panic!("not accepted");
    };
    assert_eq!(line.ask(sent).await, PhoneReply::Done);
    let view = line
        .until(|view| status(view, &task) == Some(CrewStatus::Working))
        .await;
    assert_eq!(view.tasks.len(), 1);
    let pictures = fs::read_dir(home.state().join("phone/photos")).unwrap();
    assert_eq!(pictures.count(), 1);
    let pushed = watching.receive().await;
    assert!(
        matches!(&pushed, PhoneReply::View(view) if !view.tasks.is_empty()),
        "{pushed:?}"
    );
    let not_a_picture = Photo {
        data: STANDARD.encode(b"text"),
    };
    let refused = line.ask(message("two", "see", vec![not_a_picture])).await;
    refused_as(&refused, PhoneRefusal::Request);

    let steer = PhoneRequest::Steer {
        key: "steer".to_owned(),
        task: task.clone(),
        message: "keep it short".to_owned(),
    };
    assert_eq!(line.ask(steer).await, PhoneReply::Done);
    let go_on = |key: &str| PhoneRequest::Continue {
        key: key.to_owned(),
        task: task.clone(),
    };
    refused_as(&line.ask(go_on("early")).await, PhoneRefusal::Request);
    let stop = |key: &str| PhoneRequest::Stop {
        key: key.to_owned(),
        task: task.clone(),
    };
    assert_eq!(line.ask(stop("stop")).await, PhoneReply::Done);
    let stopped = line
        .until(|view| status(view, &task) == Some(CrewStatus::Failed))
        .await;
    assert!(stopped.cards.iter().any(|card| card.task == task));
    refused_as(&line.ask(stop("again")).await, PhoneRefusal::Request);
    assert_eq!(line.ask(go_on("go")).await, PhoneReply::Done);
    line.until(|view| status(view, &task) == Some(CrewStatus::Working))
        .await;
    assert_eq!(line.ask(stop("last")).await, PhoneReply::Done);
    line.until(|view| status(view, &task) == Some(CrewStatus::Failed))
        .await;
    assert_eq!(line.ask(PhoneRequest::Leave).await, PhoneReply::Done);
}

fn registration(key: u8) -> PushRegistration {
    PushRegistration {
        service: PushService::Apns,
        token: "0a1b2c".to_owned(),
        environment: PushEnvironment::Production,
        grant: "1900000000.signature".to_owned(),
        key: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([key; 32]),
        withdrawals: true,
    }
}

async fn posted(home: &Home, count: usize) -> Vec<(RelayPath, RelayPost)> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while home.posts().len() < count {
        assert!(Instant::now() < deadline, "{} posts", home.posts().len());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    home.posts()
}

async fn register(line: &mut Line, registration: PushRegistration) -> PhoneReply {
    line.ask(PhoneRequest::Push {
        registration: Some(registration),
    })
    .await
}

fn card_of(payload: &PushPayload) -> String {
    match payload {
        PushPayload::Card { card, .. } => card.clone(),
        PushPayload::Withdraw { cards, .. } => cards[0].card.clone(),
    }
}

async fn failed_task(line: &mut Line, key: &str) -> String {
    let PhoneReply::Accepted { task } = line.ask(message(key, "check it", Vec::new())).await else {
        panic!("not accepted");
    };
    line.until(|view| status(view, &task) == Some(CrewStatus::Failed))
        .await;
    task
}

#[tokio::test]
async fn a_card_is_pushed_sealed_and_withdrawn_when_it_leaves() {
    let home = Home::start(Some("read line\nexec /bin/sleep 30\n"));
    let handset = Handset::new();
    let mut line = handset.joined(&home).await;
    let short = PushRegistration {
        key: "short".to_owned(),
        ..registration(7)
    };
    refused_as(&register(&mut line, short).await, PhoneRefusal::Request);
    let kept = register(&mut line, registration(7)).await;
    assert_eq!(kept, PhoneReply::PushKept { kept: true });

    let PhoneReply::Accepted { task } = line.ask(message("m", "secret words", Vec::new())).await
    else {
        panic!("not accepted");
    };
    line.until(|view| status(view, &task) == Some(CrewStatus::Working))
        .await;
    let stop = PhoneRequest::Stop {
        key: "s".to_owned(),
        task: task.clone(),
    };
    assert_eq!(line.ask(stop).await, PhoneReply::Done);
    let posts = posted(&home, 1).await;
    let (path, post) = &posts[0];
    assert_eq!(*path, RelayPath::Push);
    assert_eq!(post.token, "0a1b2c");
    assert!(!post.sealed.contains("stopped"));
    assert!(open(&registration(8).key, &post.sealed).is_none());
    let card = open(&registration(7).key, &post.sealed).unwrap();
    assert_eq!(card_of(&card), task);

    let go_on = PhoneRequest::Continue {
        key: "g".to_owned(),
        task: task.clone(),
    };
    assert_eq!(line.ask(go_on).await, PhoneReply::Done);
    let posts = posted(&home, 2).await;
    assert_eq!(posts[1].0, RelayPath::Withdraw);
    let withdrawn = open(&registration(7).key, &posts[1].1.sealed).unwrap();
    assert_eq!(card_of(&withdrawn), task);

    home.relay.status.store(410, Ordering::SeqCst);
    let stop = PhoneRequest::Stop {
        key: "s2".to_owned(),
        task: task.clone(),
    };
    line.until(|view| status(view, &task) == Some(CrewStatus::Working))
        .await;
    assert_eq!(line.ask(stop).await, PhoneReply::Done);
    posted(&home, 3).await;
    home.relay.status.store(0, Ordering::SeqCst);
    let go_on = PhoneRequest::Continue {
        key: "g2".to_owned(),
        task: task.clone(),
    };
    line.until(|view| status(view, &task) == Some(CrewStatus::Failed))
        .await;
    assert_eq!(line.ask(go_on).await, PhoneReply::Done);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(home.posts().len(), 3);
}

#[tokio::test]
async fn late_pushes_from_two_computers_stay_with_the_computer_that_sealed_them() {
    let (first, second) = (Home::start(None), Home::start(None));
    let handset = Handset::new();
    let mut to_first = handset.joined(&first).await;
    let mut to_second = handset.joined(&second).await;
    register(&mut to_first, registration(1)).await;
    register(&mut to_second, registration(2)).await;

    let here = failed_task(&mut to_first, "here").await;
    let there = failed_task(&mut to_second, "there").await;
    let late_first = posted(&first, 1).await.remove(0).1;
    let late_second = posted(&second, 1).await.remove(0).1;

    assert!(open(&registration(1).key, &late_second.sealed).is_none());
    let opened = open(&registration(2).key, &late_second.sealed).unwrap();
    assert_eq!(card_of(&opened), there);
    let opened = open(&registration(1).key, &late_first.sealed).unwrap();
    assert_eq!(card_of(&opened), here);
    let stale = PhoneRequest::Stop {
        key: "late".to_owned(),
        task: here,
    };
    refused_as(&to_first.ask(stale).await, PhoneRefusal::Request);
}

#[tokio::test]
async fn offline_phone_cannot_replay_after_revocation() -> Result<(), Box<dyn std::error::Error>> {
    let home = Home::start(None);
    let handset = Handset::new();
    let mut stale = handset.joined(&home).await;
    let queued = message("offline", "queued while offline", vec![]);
    let (pin, _) = home.link().await;
    let device = tls::pin(&handset.certificate)?;
    assert_eq!(
        home.local(LocalRequest::RemovePhone { device }).await,
        LocalReply::Done
    );
    refused_as(&stale.ask(queued.clone()).await, PhoneRefusal::Unpaired);
    let (_, refused) = handset.greet(&home, &pin, HELLO).await;
    refused_as(&refused, PhoneRefusal::Unpaired);
    let mut other = Handset::new().joined(&home).await;
    assert!(other.view().await.tasks.is_empty());
    assert!(matches!(
        other.ask(queued.clone()).await,
        PhoneReply::Accepted { .. }
    ));
    assert_eq!(other.ask(queued).await, PhoneReply::Done);
    assert_eq!(other.view().await.tasks.len(), 1);
    Ok(())
}

#[tokio::test]
#[ignore = "pending I07-E30"]
async fn same_outbox_key_is_private_to_each_phone() {
    let home = Home::start(None);
    let mut first = Handset::new().joined(&home).await;
    let mut second = Handset::new().joined(&home).await;
    let a = message("1", "from first", vec![]);
    let b = message("1", "from second", vec![]);
    let results = tokio::join!(first.ask(a.clone()), second.ask(b.clone()));
    assert!(
        matches!(&results, (PhoneReply::Accepted { task: x }, PhoneReply::Accepted { task: y }) if x != y),
        "{results:?}"
    );
    assert_eq!(second.ask(b).await, PhoneReply::Done);
    assert_eq!(first.ask(a).await, PhoneReply::Done);
    assert_eq!(first.view().await.tasks.len(), 2);
}

#[tokio::test]
async fn late_push_cannot_restore_revoked_access() -> Result<(), Box<dyn std::error::Error>> {
    let home = Home::start(None);
    let handset = Handset::new();
    let mut line = handset.joined(&home).await;
    let key = registration(4);
    assert_eq!(
        register(&mut line, key.clone()).await,
        PhoneReply::PushKept { kept: true }
    );
    let task = failed_task(&mut line, "first").await;
    let delayed = posted(&home, 1).await.remove(0).1;
    let device = tls::pin(&handset.certificate)?;
    assert_eq!(
        home.local(LocalRequest::RemovePhone { device }).await,
        LocalReply::Done
    );
    let stale = open(&key.key, &delayed.sealed).ok_or("unreadable push")?;
    assert_eq!(card_of(&stale), task);
    refused_as(
        &line
            .ask(PhoneRequest::Continue {
                key: "late".into(),
                task: card_of(&stale),
            })
            .await,
        PhoneRefusal::Unpaired,
    );
    let mut current = Handset::new().joined(&home).await;
    assert_eq!(
        status(&current.view().await, &task),
        Some(CrewStatus::Failed)
    );
    Ok(())
}

#[test]
fn reject_modified_push_fixtures() -> Result<(), Box<dyn std::error::Error>> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let examples: serde_json::Value =
        serde_json::from_str(include_str!("../../../../fixtures/phone/v1/push.json"))?;
    let entries = examples["sealed"].as_array().ok_or("missing examples")?;
    assert!(!entries.is_empty());
    for entry in entries {
        let key = entry["key"].as_str().ok_or("key")?;
        let sealed = entry["sealed"].as_str().ok_or("sealed")?;
        let clear = open(key, sealed).ok_or("failed to open example")?;
        assert_eq!(serde_json::to_value(clear)?, entry["payload"]);
        let bytes = URL_SAFE_NO_PAD.decode(sealed)?;
        for offset in [0, 12, bytes.len() - 1] {
            let mut altered = bytes.clone();
            altered[offset] ^= 1;
            assert!(open(key, &URL_SAFE_NO_PAD.encode(altered)).is_none());
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "pending I06-E22"]
async fn rejected_photo_batch_leaves_no_private_files() -> Result<(), Box<dyn std::error::Error>> {
    let home = Home::start(None);
    let mut line = Handset::new().joined(&home).await;
    let photos = [[0xff, 0xd8, 0xff, 0xe0], [0, 0, 0, 0]].map(|bytes| Photo {
        data: STANDARD.encode(bytes),
    });
    let refused = line.ask(message("batch", "review", photos.into())).await;
    refused_as(&refused, PhoneRefusal::Request);
    assert!(line.view().await.tasks.is_empty());
    let saved = home.state().join("phone/photos");
    if saved.try_exists()? {
        assert!(fs::read_dir(saved)?.next().is_none());
    }
    assert!(matches!(
        line.ask(message("batch", "review", vec![])).await,
        PhoneReply::Accepted { .. }
    ));
    Ok(())
}
