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
use orbist_engine::{
    desktop,
    execution::{Programs, ToolServer},
    work,
};
use orbist_fleet::{Coordinator, Link, Replica, Replicated, Topology};
use orbist_protocol::{
    CrewStatus, LocalReply, LocalRequest, NodeKey, PeerIdentity, PhoneRefusal, PhoneReply,
    PhoneRequest, PhoneSystem, PhoneView, Photo, PushEnvironment, PushPayload, PushRegistration,
    PushService, RelayPost, TailnetId,
};
use orbist_store::Store;
#[path = "../../tests/support/handset.rs"]
mod handset;
use super::{
    advertised,
    nearby::{HINT, SERVICE},
    push::{Relay, RelayPath, open},
    relay::{Hosted, relay_url},
};
use crate::{local::call, service::Service, staged::Staged, testing::Embedded};
use handset::{Handset, Socket, exchange};
use orbist_mobile::tls;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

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
    service: Embedded,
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
            service,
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
        assert!(link.starts_with("orbist://join?as=view&"), "{link}");
        assert!(link.contains(&format!("&at={}&", self.address)), "{link}");
        let part = |name: &str| {
            link.split(['?', '&'])
                .find_map(|part| part.strip_prefix(name))
                .unwrap()
                .to_owned()
        };
        (part("key="), part("code="))
    }

    fn posts(&self) -> Vec<(RelayPath, RelayPost)> {
        self.relay.posts.lock().unwrap().clone()
    }
}

struct Line<'a> {
    service: &'a Embedded,
    pin: String,
}

impl Line<'_> {
    async fn ask(&mut self, request: PhoneRequest) -> PhoneReply {
        let pin = self.pin.clone();
        tokio::task::yield_now().await;
        self.service
            .run_with_service(move |home, service| super::serve(home, service, &pin, request))
            .unwrap()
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
    async fn native(&self, home: &Home) -> Socket {
        let (pin, code) = home.link().await;
        assert!(
            self.pair(home.address, &pin, &code)
                .await
                .unwrap()
                .starts_with("HTTP/1.1 201")
        );
        let mut ws = self.connect(home.address, &pin).await.unwrap();
        let hello = json!({"t":"hello","as":"view","system":"android","protocolVersion":"16.0.0"});
        assert_eq!(exchange(&mut ws, hello).await.unwrap()["t"], "welcome");
        ws
    }

    async fn joined<'a>(&self, home: &'a Home) -> Line<'a> {
        let (pin, code) = home.link().await;
        let reply = self.pair(home.address, &pin, &code).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 201"), "{reply}");
        Line {
            service: &home.service,
            pin: tls::pin(&self.certificate).unwrap(),
        }
    }
}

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
    let address: SocketAddr = part("at=").parse().unwrap();

    let revoked = call(&state, &LocalRequest::RevokeInvites).await.unwrap();
    assert_eq!(revoked, LocalReply::Done);
    let reply = Handset::new()
        .pair(address, part("key="), part("code="))
        .await
        .unwrap();
    assert!(reply.starts_with("HTTP/1.1 401"));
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
    let reply = Handset::new().pair(typed, &pin, &code).await.unwrap();
    assert!(reply.starts_with("HTTP/1.1 201"));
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
    assert!(handset.connect(home.address, &pin).await.is_err());
    assert!(
        handset
            .pair(home.address, &pin, &code)
            .await
            .unwrap()
            .starts_with("HTTP/1.1 201")
    );
    assert!(
        Handset::new()
            .pair(home.address, &pin, &code)
            .await
            .unwrap()
            .starts_with("HTTP/1.1 401")
    );
    for (role, version) in [("work", "16.0.0"), ("view", "1.0.0")] {
        let mut ws = handset.connect(home.address, &pin).await.unwrap();
        let hello = json!({"t":"hello","as":role,"system":"android","protocolVersion":version});
        assert!(exchange(&mut ws, hello).await.is_err());
    }
    *home.node.lock().unwrap() = Some("node-impostor".to_owned());
    assert!(handset.connect(home.address, &pin).await.is_err());
    *home.node.lock().unwrap() = None;
    handset.connect(home.address, &pin).await.unwrap();
}

#[tokio::test]
async fn phone_changes_apply_once_and_drive_the_run() {
    let home = Home::start(Some("read line\nexec /bin/sleep 30\n"));
    let handset = Handset::new();
    let mut line = handset.joined(&home).await;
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
    let mut events = orbist_trace::subscribe();
    assert_eq!(line.ask(PhoneRequest::Leave).await, PhoneReply::Done);
    assert!(
        std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| { event["event"] == "phone.leave" && event["fields"]["success"] == true })
    );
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

async fn register(line: &mut Line<'_>, registration: PushRegistration) -> PhoneReply {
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

async fn failed_task(line: &mut Line<'_>, key: &str) -> String {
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
    let mut events = orbist_trace::subscribe();
    let short = PushRegistration {
        key: "short".to_owned(),
        ..registration(7)
    };
    refused_as(&register(&mut line, short).await, PhoneRefusal::Request);
    let kept = register(&mut line, registration(7)).await;
    assert_eq!(kept, PhoneReply::PushKept { kept: true });
    let pushes: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| event["event"] == "phone.push")
        .collect();
    drop(events);
    for success in [false, true] {
        assert!(pushes.iter().any(
            |event| event["fields"]["success"] == success && event["fields"]["kept"] == success
        ));
    }
    for event in pushes {
        assert!(
            event["fields"]
                .as_object()
                .unwrap()
                .keys()
                .all(|field| matches!(field.as_str(), "site" | "thread" | "success" | "kept"))
        );
    }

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
    assert!(handset.connect(home.address, &pin).await.is_err());
    let mut other = Handset::new().joined(&home).await;
    assert_eq!(other.view().await.tasks, []);
    assert!(matches!(
        other.ask(queued.clone()).await,
        PhoneReply::Accepted { .. }
    ));
    assert_eq!(other.ask(queued).await, PhoneReply::Done);
    assert_eq!(other.view().await.tasks.len(), 1);
    Ok(())
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn re_pairing_the_same_phone_stops_the_running_turn_once() -> anyhow::Result<()> {
    let home = Home::start(Some("read line\necho $$ >> launches\nexec /bin/sleep 120"));
    let handset = Handset::new();
    let mut line = handset.joined(&home).await;
    let PhoneReply::Accepted { task } = line.ask(message("run", "run once", vec![])).await else {
        anyhow::bail!("not accepted")
    };
    line.until(|view| status(view, &task) == Some(CrewStatus::Working))
        .await;
    let directory = home
        .service
        .run(|home| {
            orbist_engine::desktop::runs(home).unwrap()[0]
                .directory
                .clone()
        })
        .unwrap();
    let launches = directory.join("launches");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !launches.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    let (_, code) = home.link().await;
    let pin = line.pin.clone();
    home.service
        .run(move |home| {
            let mut phone = super::phone(home, &pin).unwrap().unwrap();
            phone.grant = super::hashed(&code);
            super::join(home, &code, &phone, true).unwrap();
        })
        .unwrap();
    line.until(|view| status(view, &task) == Some(CrewStatus::Failed))
        .await;
    let device = line.pin.clone();
    assert_eq!(
        home.local(LocalRequest::RemovePhone { device }).await,
        LocalReply::Done
    );
    let mut paired = handset.joined(&home).await;
    let before = paired.view().await;
    assert_eq!(before.tasks.len(), 1);
    assert_eq!(status(&before, &task), Some(CrewStatus::Failed));
    assert_eq!(fs::read_to_string(&launches)?.lines().count(), 1);
    let caller = |task: &str| {
        let task = task.to_owned();
        home.service
            .run(move |home| home.check_caller(&task))
            .unwrap()
    };
    assert_eq!(caller(&task), Err(orbist_protocol::Refusal::Revoked));
    let PhoneReply::Accepted { task: fresh } = paired.ask(message("run", "run once", vec![])).await
    else {
        anyhow::bail!("a new grant did not start its own task for a reused key")
    };
    assert_ne!(fresh, task);
    assert_eq!(
        paired.ask(message("run", "run once", vec![])).await,
        PhoneReply::Done
    );
    let after = paired.view().await;
    assert_eq!(after.tasks.len(), 2);
    assert_eq!(status(&after, &task), Some(CrewStatus::Failed));
    let started = fresh.clone();
    let fresh_launches = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let started = started.clone();
            let directory = home
                .service
                .run(move |home| {
                    orbist_engine::desktop::runs(home)
                        .unwrap()
                        .into_iter()
                        .find(|run| run.task == started)
                        .map(|run| run.directory)
                })
                .unwrap()
                .filter(|directory| !directory.as_os_str().is_empty());
            if let Some(launches) = directory.map(|directory| directory.join("launches"))
                && launches.exists()
            {
                return launches;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    assert_ne!(fresh_launches, launches);
    assert_eq!(fs::read_to_string(&fresh_launches)?.lines().count(), 1);
    assert_eq!(fs::read_to_string(&launches)?.lines().count(), 1);
    assert_eq!(
        status(&paired.view().await, &task),
        Some(CrewStatus::Failed)
    );
    assert_eq!(caller(&task), Err(orbist_protocol::Refusal::Revoked));
    assert_eq!(caller(&fresh), Ok(()));
    let device = paired.pin.clone();
    assert_eq!(
        home.local(LocalRequest::RemovePhone { device }).await,
        LocalReply::Done
    );
    assert_eq!(caller(&fresh), Err(orbist_protocol::Refusal::Revoked));
    Ok(())
}

#[tokio::test]
async fn phone_answers_preserve_ownership_and_desktop_resumes_clear_it() {
    let home = Home::start(None);
    let mut first = Handset::new().joined(&home).await;
    let mut other = Handset::new().joined(&home).await;
    let task = failed_task(&mut first, "first").await;
    let key = Coordinator::caller_key(&task);
    let binding = || {
        let key = key.clone();
        home.service
            .run(move |home| home.lookup(orbist_store::Scope::Engine, &key).unwrap())
            .unwrap()
    };
    let block = |question: &'static str| {
        let task = task.clone();
        home.service
            .run(move |home| work::block(home, &task, question).unwrap())
            .unwrap();
    };
    let answer = |question: &str| PhoneRequest::Answer {
        task: task.clone(),
        key: question.into(),
        question: question.into(),
        answer: "yes".into(),
    };
    block("another-phone");
    assert_eq!(other.ask(answer("another-phone")).await, PhoneReply::Done);
    assert_eq!(binding().unwrap().value["pin"], first.pin);
    block("desktop");
    assert_eq!(
        home.local(LocalRequest::Answer {
            task: task.clone(),
            question: "desktop".into(),
            answer: "yes".into()
        })
        .await,
        LocalReply::Done
    );
    assert!(binding().is_none());
    block("desktop-task");
    assert_eq!(other.ask(answer("desktop-task")).await, PhoneReply::Done);
    assert!(binding().is_none());
    assert_eq!(
        other
            .ask(PhoneRequest::Continue {
                key: "retry-from-phone".into(),
                task: task.clone(),
            })
            .await,
        PhoneReply::Done
    );
    assert_eq!(binding().unwrap().value["pin"], other.pin);
    other
        .until(|view| status(view, &task) == Some(CrewStatus::Failed))
        .await;
    assert_eq!(
        home.local(LocalRequest::Retry { task }.keyed("desktop-retry".into()))
            .await,
        LocalReply::Done
    );
    assert!(binding().is_none());
}

#[tokio::test]
async fn retaining_history_removes_the_caller_of_a_deleted_task() {
    let home = Home::start(None);
    let mut phone = Handset::new().joined(&home).await;
    let task = failed_task(&mut phone, "delete").await;
    home.service
        .run(move |home| {
            let key = Coordinator::caller_key(&task);
            let id = orbist_domain::tasks::TaskId(task);
            assert!(
                home.lookup(orbist_store::Scope::Engine, &key)
                    .unwrap()
                    .is_some()
            );
            work::close_task(home, &id, 1).unwrap();
            assert_eq!(work::retain_tasks(home, 2).unwrap(), [id]);
            assert!(
                home.lookup(orbist_store::Scope::Engine, &key)
                    .unwrap()
                    .is_none()
            );
        })
        .unwrap();
}

#[tokio::test]
async fn same_outbox_key_is_private_to_each_phone() {
    let home = Home::start(None);
    let mut first = Handset::new().native(&home).await;
    let mut second = Handset::new().native(&home).await;
    let send = |text: &str, id: u64| json!({"t":"invoke","id":id,"channel":"inf:converse","args":[{"key":"1","text":text,"images":[]}]});
    for id in [1, 2] {
        let (a, b) = tokio::join!(
            exchange(&mut first, send("from first", id)),
            exchange(&mut second, send("from second", id))
        );
        assert_eq!(a.unwrap()["value"]["ok"], true);
        assert_eq!(b.unwrap()["value"]["ok"], true);
    }
    let tasks = board(&mut first).await;
    assert_eq!(tasks.len(), 2);
    assert_ne!(tasks[0]["id"], tasks[1]["id"]);
    assert!(tasks.iter().any(|t| t["title"] == "from first"));
    assert!(tasks.iter().any(|t| t["title"] == "from second"));
}

async fn board(ws: &mut Socket) -> Vec<Value> {
    let frame = json!({"t":"invoke","id":10,"channel":"inf:tasks:board","args":[]});
    exchange(ws, frame).await.unwrap()["value"]["tasks"]
        .as_array()
        .unwrap()
        .clone()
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

#[tokio::test]
async fn native_composer_counts_utf16_for_strings_and_objects() -> anyhow::Result<()> {
    let home = Home::start(None);
    let mut ws = Handset::new().native(&home).await;
    let mut id = 0;
    for units in [19_999, 20_000, 20_001] {
        let text = "漢a😀".repeat(4999) + &"漢".repeat(units - 19_996);
        for arg in [json!(text), json!({"text":text})] {
            id += 1;
            let frame = json!({"t":"invoke","id":id,"channel":"inf:converse","args":[arg]});
            assert_eq!(exchange(&mut ws, frame).await?["ok"], units <= 20_000);
        }
    }
    Ok(())
}

#[test]
fn oversized_jpeg_rejects_whole_batch_until_replaced() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let photo = |size| {
        let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0];
        bytes.resize(size, 0);
        Photo {
            data: STANDARD.encode(bytes),
        }
    };
    let limit = 4 << 20;
    assert!(super::pictures(root.path(), &[photo(16), photo(limit + 1)]).is_err());
    assert!(!root.path().join("phone/photos").exists());
    let paths =
        super::pictures(root.path(), &[photo(16), photo(limit)]).map_err(anyhow::Error::msg)?;
    assert_eq!(paths.len(), 2);
    Ok(())
}

#[tokio::test]
async fn rejected_photo_batch_leaves_no_private_files() -> Result<(), Box<dyn std::error::Error>> {
    let home = Home::start(None);
    let mut line = Handset::new().native(&home).await;
    let photos = [[0xff, 0xd8, 0xff, 0xe0], [0, 0, 0, 0]].map(
        |bytes| json!({"mimeType":"image/jpeg","data":STANDARD.encode(bytes),"name":"Photo.jpg"}),
    );
    let send = |images: Value, id: u64| json!({"t":"invoke","id":id,"channel":"inf:converse","args":[{"key":"batch","text":"review","images":images}]});
    assert_eq!(
        exchange(&mut line, send(json!(photos), 1)).await.unwrap()["ok"],
        false
    );
    assert_eq!(board(&mut line).await, Vec::<Value>::new());
    let saved = home.state().join("phone/photos");
    if saved.try_exists()? {
        assert!(fs::read_dir(saved)?.next().is_none());
    }
    assert_eq!(
        exchange(&mut line, send(json!([]), 2)).await.unwrap()["value"]["ok"],
        true
    );
    assert_eq!(board(&mut line).await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn unkeyed_native_message_replays_only_in_its_own_session() -> anyhow::Result<()> {
    let home = Home::start(None);
    let phone = Handset::new();
    let mut ws = phone.native(&home).await;
    let frame = json!({"t":"invoke","id":1,"channel":"inf:converse","args":[{"text":"native composer","images":[]}]});
    for _ in 0..2 {
        assert_eq!(exchange(&mut ws, frame.clone()).await?["value"]["ok"], true);
    }
    assert_eq!(board(&mut ws).await.len(), 1);
    let (pin, _) = home.link().await;
    let mut again = phone.connect(home.address, &pin).await?;
    let hello = json!({"t":"hello","as":"view","system":"android","protocolVersion":"16.0.0"});
    exchange(&mut again, hello).await?;
    assert_eq!(exchange(&mut again, frame).await?["value"]["ok"], true);
    assert_eq!(board(&mut again).await.len(), 2);
    Ok(())
}

#[tokio::test]
async fn welcome_advertises_workspace_capabilities_and_rotates_pairing_id() -> anyhow::Result<()> {
    let home = Home::start(None);
    let phone = Handset::new();
    let (pin, code) = home.link().await;
    assert!(
        phone
            .pair(home.address, &pin, &code)
            .await?
            .starts_with("HTTP/1.1 201")
    );
    let hello = json!({"t":"hello","as":"view","system":"android","protocolVersion":"16.0.0"});
    let mut ws = phone.connect(home.address, &pin).await?;
    let welcome = exchange(&mut ws, hello.clone()).await?;
    let changes = welcome["changes"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing changes"))?;
    let channels = welcome["channels"].as_array().unwrap();
    assert!(channels.iter().any(|c| c == "inf:automation:list"));
    assert!(!channels.iter().any(|c| c == "inf:knowledge:list"));
    assert!(changes.iter().any(|c| c == "orbist-workspace-v1"));
    assert!(changes.iter().any(|c| c == "orbist-keyed-asks-v1"));
    let first_id = welcome["orbistPairingId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| anyhow::anyhow!("missing orbistPairingId"))?
        .to_owned();
    assert_ne!(first_id, code);
    assert_ne!(first_id, super::hashed(&code));
    drop(ws);

    let mut reconnected = phone.connect(home.address, &pin).await?;
    let second_welcome = exchange(&mut reconnected, hello.clone()).await?;
    assert_eq!(second_welcome["orbistPairingId"], first_id);
    drop(reconnected);

    let (_, next_code) = home.link().await;
    let body =
        json!({"code":next_code,"system":"android","kind":"view","name":"Pocket","again":true})
            .to_string();
    let mut stream = phone.dial(home.address, &pin).await?;
    let req = format!(
        "POST /pair HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).await?;
    let mut response = String::new();
    stream.read_to_string(&mut response).await?;
    assert!(response.starts_with("HTTP/1.1 201"), "{response}");

    let mut rotated = phone.connect(home.address, &pin).await?;
    let third_welcome = exchange(&mut rotated, hello).await?;
    let rotated_id = third_welcome["orbistPairingId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| anyhow::anyhow!("missing rotated orbistPairingId"))?;
    assert_ne!(rotated_id, first_id);
    Ok(())
}

async fn invoke(ws: &mut Socket, id: u64, channel: &str, args: Value) -> Value {
    let frame = json!({"t":"invoke","id":id,"channel":channel,"args":args});
    exchange(ws, frame).await.unwrap()
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn scoped_conversation_paging_ties_and_bad_project_fail_closed() -> anyhow::Result<()> {
    let home = Home::start(None);
    let project_dir = home.folder.path().join("garden");
    fs::create_dir_all(&project_dir)?;
    assert_eq!(
        home.local(LocalRequest::AddProject {
            folder: project_dir.display().to_string(),
            goal: "Garden".to_owned(),
        })
        .await,
        LocalReply::Done
    );
    let LocalReply::View(local_view) = home.local(LocalRequest::View).await else {
        anyhow::bail!("view failed");
    };
    let project_id = local_view
        .mates
        .iter()
        .find(|m| m.id != "global")
        .ok_or_else(|| anyhow::anyhow!("missing added project"))?
        .id
        .clone();

    let mut ws = Handset::new().native(&home).await;

    let board_reply = invoke(&mut ws, 1, "inf:tasks:board", json!([])).await;
    assert_eq!(board_reply["ok"], true);
    let projects = board_reply["value"]["projects"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing projects"))?;
    let added = projects
        .iter()
        .find(|p| p["id"] == project_id)
        .ok_or_else(|| anyhow::anyhow!("empty project missing from board"))?;
    let project_key = added["key"]
        .as_str()
        .filter(|k| !k.is_empty())
        .ok_or_else(|| anyhow::anyhow!("missing project key"))?
        .to_owned();
    assert!(added["repo"]["name"].is_string());

    assert_eq!(
        invoke(
            &mut ws,
            2,
            "inf:converse",
            json!([{"text":"global ask","images":[],"key":"g-1"}])
        )
        .await["value"]["ok"],
        true
    );
    assert_eq!(
        invoke(
            &mut ws,
            3,
            "inf:converse",
            json!([{"text":"garden ask","focusedProjectId":project_id,"images":[],"key":"p-1"}])
        )
        .await["value"]["ok"],
        true
    );

    let global_turn = invoke(
        &mut ws,
        4,
        "inf:conversation:last-turn",
        json!([{"projectId":"global"}]),
    )
    .await;
    assert_eq!(global_turn["value"]["you"], "global ask");

    let project_turn = invoke(
        &mut ws,
        5,
        "inf:conversation:last-turn",
        json!([{"projectId":project_id}]),
    )
    .await;
    assert_eq!(project_turn["value"]["you"], "garden ask");

    let missing_state = invoke(
        &mut ws,
        6,
        "inf:conversation:state",
        json!([{"projectId":"project/999"}]),
    )
    .await;
    assert_eq!(missing_state["ok"], true);
    assert_eq!(missing_state["value"], json!({"busy": false}));
    assert_eq!(
        invoke(
            &mut ws,
            7,
            "inf:conversation:last-turn",
            json!([{"projectId":null}])
        )
        .await["ok"],
        false
    );
    assert_eq!(
        invoke(
            &mut ws,
            8,
            "inf:conversation:thread",
            json!([{"projectId":"unknown","limit":10}])
        )
        .await["ok"],
        false
    );

    let garden_task_id = board(&mut ws)
        .await
        .into_iter()
        .find(|t| t["title"] == "garden ask")
        .ok_or_else(|| anyhow::anyhow!("missing garden task"))?["id"]
        .as_str()
        .unwrap()
        .to_owned();
    home.service
        .run_with_service(move |home, _| {
            orbist_engine::desktop::record_turn(
                home,
                &garden_task_id,
                &orbist_engine::desktop::Turn {
                    message: "checked garden".to_owned(),
                    tokens: 10,
                    duration_ms: 0,
                    calls: Vec::new(),
                },
            )
        })
        .unwrap()?;

    let feed = invoke(&mut ws, 9, "inf:feed:recent", json!([])).await;
    let feed_items = feed["value"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing feed"))?;
    assert!(feed_items.iter().any(|item| {
        item["taskKey"]
            .as_str()
            .is_some_and(|k| k.starts_with(&format!("{project_key}-")))
    }));

    let page1 = invoke(&mut ws, 10, "inf:conversation:thread", json!([{"limit":1}])).await;
    assert_eq!(page1["ok"], true);
    assert_eq!(page1["value"]["more"], true);
    let r1 = &page1["value"]["rounds"][0];
    let at1 = r1["at"]
        .as_f64()
        .ok_or_else(|| anyhow::anyhow!("missing at"))?;
    assert!(at1 > 0.0);
    let id1 = r1["id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("missing id"))?;

    let page2 = invoke(
        &mut ws,
        11,
        "inf:conversation:thread",
        json!([{"limit":10,"before":{"at":at1,"id":id1}}]),
    )
    .await;
    assert_eq!(page2["ok"], true);
    assert_eq!(page2["value"]["more"], false);
    let r2 = page2["value"]["rounds"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing rounds"))?;
    assert_eq!(r2.len(), 1);
    assert_ne!(r2[0]["id"], id1);
    Ok(())
}

#[tokio::test]
async fn keyed_replay_rejects_changed_payload_or_scope_and_persists_across_reconnect()
-> anyhow::Result<()> {
    let home = Home::start(None);
    let project_dir = home.folder.path().join("orchard");
    fs::create_dir_all(&project_dir)?;
    assert_eq!(
        home.local(LocalRequest::AddProject {
            folder: project_dir.display().to_string(),
            goal: "Orchard".to_owned(),
        })
        .await,
        LocalReply::Done
    );
    let LocalReply::View(local_view) = home.local(LocalRequest::View).await else {
        anyhow::bail!("view failed");
    };
    let project_id = local_view
        .mates
        .iter()
        .find(|m| m.id != "global")
        .ok_or_else(|| anyhow::anyhow!("missing added project"))?
        .id
        .clone();

    let phone = Handset::new();
    let (pin, code) = home.link().await;
    assert!(
        phone
            .pair(home.address, &pin, &code)
            .await?
            .starts_with("HTTP/1.1 201")
    );
    let hello = json!({"t":"hello","as":"view","system":"android","protocolVersion":"16.0.0"});
    let mut ws = phone.connect(home.address, &pin).await?;
    exchange(&mut ws, hello.clone()).await?;

    let ask = json!([{"text":"water orchard","focusedProjectId":project_id,"images":[],"key":"k-replay"}]);
    assert_eq!(
        invoke(&mut ws, 1, "inf:converse", ask.clone()).await["value"]["ok"],
        true
    );
    drop(ws);

    let mut ws2 = phone.connect(home.address, &pin).await?;
    exchange(&mut ws2, hello).await?;
    assert_eq!(
        invoke(&mut ws2, 1, "inf:converse", ask).await["value"]["ok"],
        true
    );
    assert_eq!(board(&mut ws2).await.len(), 1);

    let changed_text = json!([{"text":"prune orchard","focusedProjectId":project_id,"images":[],"key":"k-replay"}]);
    assert_eq!(
        invoke(&mut ws2, 2, "inf:converse", changed_text).await["ok"],
        false
    );

    let changed_scope = json!([{"text":"water orchard","images":[],"key":"k-replay"}]);
    assert_eq!(
        invoke(&mut ws2, 3, "inf:converse", changed_scope).await["ok"],
        false
    );
    assert_eq!(board(&mut ws2).await.len(), 1);
    Ok(())
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn tasks_search_detail_crewmate_live_and_state_guards() -> anyhow::Result<()> {
    let home = Home::start(None);
    let mut ws = Handset::new().native(&home).await;

    let jpeg = STANDARD.encode([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10]);
    assert_eq!(
        invoke(
            &mut ws,
            1,
            "inf:converse",
            json!([{"text":"inspect garden","images":[{"mimeType":"image/jpeg","data":jpeg,"name":"p.jpg"}],"key":"photo-1"}])
        )
        .await["value"]["ok"],
        true
    );
    assert_eq!(
        invoke(
            &mut ws,
            2,
            "inf:converse",
            json!([{"text":"Photos from the phone: keep this literal","images":[],"key":"lit-1"}])
        )
        .await["value"]["ok"],
        true
    );

    let tasks = board(&mut ws).await;
    assert_eq!(tasks.len(), 2);
    let photo_task = tasks
        .iter()
        .find(|t| t["title"] == "inspect garden")
        .ok_or_else(|| anyhow::anyhow!("missing photo task"))?;
    let photo_task_id = photo_task["id"].as_str().unwrap().to_owned();
    assert!(
        !photo_task["title"]
            .as_str()
            .unwrap()
            .contains("phone/photos")
    );
    assert!(photo_task["blockedBy"].is_array());
    assert!(photo_task["startedAt"].is_null());

    let lit_task = tasks
        .iter()
        .find(|t| t["title"] == "Photos from the phone: keep this literal")
        .ok_or_else(|| anyhow::anyhow!("missing literal task"))?;
    assert_eq!(
        lit_task["title"],
        "Photos from the phone: keep this literal"
    );

    let over_utf16 = format!("{}a", "😀".repeat(100));
    assert_eq!(over_utf16.encode_utf16().count(), 201);
    assert_eq!(
        invoke(&mut ws, 3, "inf:tasks:search", json!([over_utf16])).await["ok"],
        false
    );
    let exact_utf16 = "😀".repeat(100);
    assert_eq!(exact_utf16.encode_utf16().count(), 200);
    let empty_search = invoke(&mut ws, 4, "inf:tasks:search", json!([exact_utf16])).await;
    assert_eq!(empty_search["ok"], true);
    assert_eq!(empty_search["value"], json!([]));

    let found = invoke(&mut ws, 5, "inf:tasks:search", json!(["inspect"])).await;
    assert_eq!(found["value"].as_array().unwrap().len(), 1);
    assert_eq!(found["value"][0]["id"], photo_task_id);

    let detail = invoke(&mut ws, 6, "inf:tasks:detail", json!([photo_task_id])).await;
    assert_eq!(detail["ok"], true);
    assert!(
        !detail["value"]["goal"]
            .as_str()
            .unwrap()
            .contains("phone/photos")
    );

    let crew = invoke(&mut ws, 7, "inf:tasks:crewmate", json!([photo_task_id])).await;
    assert_eq!(crew["ok"], true);
    assert_eq!(crew["value"]["taskId"], photo_task_id);
    assert!(crew["value"]["lines"].is_array());

    let live = invoke(
        &mut ws,
        8,
        "inf:tasks:crewmate:live",
        json!([photo_task_id]),
    )
    .await;
    assert_eq!(live["ok"], true);
    assert!(live["value"]["text"].is_string());

    assert_eq!(
        invoke(
            &mut ws,
            9,
            "inf:task:steer",
            json!([photo_task_id, "hurry"])
        )
        .await["ok"],
        false
    );
    assert_eq!(
        invoke(&mut ws, 10, "inf:task:interrupt", json!([photo_task_id])).await["ok"],
        false
    );
    let lit_id = lit_task["id"].as_str().unwrap().to_owned();
    let finish_id = lit_id.clone();
    home.service.run_with_service(move |coordinator, _| {
        orbist_engine::work::finish_task(
            coordinator,
            &orbist_domain::tasks::TaskId(finish_id),
            None,
        )
        .unwrap();
    });
    let landed_detail = invoke(&mut ws, 13, "inf:tasks:detail", json!([lit_id])).await;
    assert_eq!(landed_detail["value"]["status"], "done");
    assert_eq!(landed_detail["value"]["moves"]["start-task"]["ok"], false);
    assert_eq!(
        landed_detail["value"]["moves"]["continue-task"]["ok"],
        false
    );
    assert_eq!(landed_detail["value"]["flags"]["ready"], false);
    for move_name in ["continue-task", "start-task", "start-again", "bad-move"] {
        assert_eq!(
            invoke(&mut ws, 14, "inf:task:run", json!([lit_id, move_name])).await["ok"],
            false,
            "landed task must refuse {move_name}"
        );
    }

    assert_eq!(detail["value"]["moves"]["start-task"]["ok"], false);
    assert_eq!(detail["value"]["moves"]["continue-task"]["ok"], true);
    assert_eq!(detail["value"]["flags"]["ready"], true);
    assert_eq!(
        invoke(
            &mut ws,
            11,
            "inf:task:run",
            json!([photo_task_id, "continue-task"])
        )
        .await["ok"],
        true
    );
    assert_eq!(
        invoke(
            &mut ws,
            12,
            "inf:task:run",
            json!([photo_task_id, "bad-move"])
        )
        .await["ok"],
        false
    );

    let active_home = Home::start(Some("read line\nexec /bin/sleep 30\n"));
    let mut active_ws = Handset::new().native(&active_home).await;
    assert_eq!(
        invoke(
            &mut active_ws,
            1,
            "inf:converse",
            json!([{"text":"running work","images":[],"key":"run-1"}])
        )
        .await["value"]["ok"],
        true
    );
    let active_id = {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let tasks = board(&mut active_ws).await;
            if let Some(t) = tasks.iter().find(|t| t["activity"] == "running") {
                break t["id"].as_str().unwrap().to_owned();
            }
            assert!(Instant::now() < deadline, "{tasks:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let active_detail = invoke(&mut active_ws, 2, "inf:tasks:detail", json!([active_id])).await;
    assert_eq!(active_detail["value"]["status"], "active");
    assert_eq!(active_detail["value"]["activity"], "running");
    assert!(
        active_detail["value"]["startedAt"]
            .as_u64()
            .is_some_and(|s| s > 0)
    );
    let active_live = invoke(
        &mut active_ws,
        3,
        "inf:tasks:crewmate:live",
        json!([active_id]),
    )
    .await;
    assert!(
        active_live["value"]["since"]
            .as_u64()
            .is_some_and(|s| s > 0)
    );
    assert_eq!(
        invoke(
            &mut active_ws,
            4,
            "inf:task:run",
            json!([active_id, "continue-task"])
        )
        .await["ok"],
        false
    );
    assert_eq!(
        invoke(
            &mut active_ws,
            5,
            "inf:task:steer",
            json!([active_id, "focus"])
        )
        .await["value"]["ok"],
        true
    );
    assert_eq!(
        invoke(&mut active_ws, 6, "inf:task:interrupt", json!([active_id])).await["value"]["ok"],
        true
    );
    let stopped_task = {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let tasks = board(&mut active_ws).await;
            if let Some(t) = tasks
                .iter()
                .find(|t| t["id"] == active_id && t["activity"] == "interrupted")
            {
                break t.clone();
            }
            assert!(Instant::now() < deadline, "{tasks:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    assert_eq!(stopped_task["moves"]["continue-task"]["ok"], true);
    assert_eq!(stopped_task["moves"]["start-task"]["ok"], false);
    assert_eq!(stopped_task["flags"]["ready"], true);
    assert_eq!(
        invoke(
            &mut active_ws,
            7,
            "inf:task:steer",
            json!([active_id, "too late"])
        )
        .await["ok"],
        false
    );
    assert_eq!(
        invoke(&mut active_ws, 8, "inf:task:interrupt", json!([active_id])).await["ok"],
        false
    );
    assert_eq!(
        invoke(
            &mut active_ws,
            9,
            "inf:task:run",
            json!([active_id, "start-task"])
        )
        .await["value"]["ok"],
        true
    );
    Ok(())
}

#[tokio::test]
async fn approvals_are_refused_and_asking_task_rejects_working_only_steer() -> anyhow::Result<()> {
    let home = Home::start(Some("read line\nexec /bin/sleep 30\n"));
    let mut ws = Handset::new().native(&home).await;
    assert_eq!(
        invoke(
            &mut ws,
            1,
            "inf:converse",
            json!([{"text":"needs approval","images":[],"key":"appr-1"}])
        )
        .await["value"]["ok"],
        true
    );
    let task_id = {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let tasks = board(&mut ws).await;
            if let Some(t) = tasks.iter().find(|t| t["activity"] == "running") {
                break t["id"].as_str().unwrap().to_owned();
            }
            assert!(Instant::now() < deadline, "{tasks:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let approval_task = task_id.clone();
    home.service.run_with_service(move |coordinator, _| {
        let ask = orbist_engine::execution::Ask {
            tool: "request_approval".to_owned(),
            detail: "Run rm -rf".to_owned(),
        };
        orbist_engine::desktop::request_approval(coordinator, &approval_task, &ask).unwrap();
    });

    let cards = invoke(&mut ws, 2, "inf:cards:list", json!([])).await["value"]
        .as_array()
        .cloned()
        .unwrap();
    let card_id = cards
        .iter()
        .find(|c| c["taskId"] == task_id && c["title"] == "Approval")
        .expect("approval card")["id"]
        .as_str()
        .unwrap()
        .to_owned();

    assert_eq!(
        invoke(&mut ws, 3, "inf:cards:reply", json!([card_id, "approve"])).await["ok"],
        false
    );
    assert_eq!(
        invoke(&mut ws, 4, "inf:cards:act", json!([card_id, "approve"])).await["ok"],
        false
    );
    assert_eq!(
        invoke(&mut ws, 5, "inf:task:steer", json!([task_id, "proceed"])).await["ok"],
        false
    );
    assert_eq!(
        invoke(&mut ws, 6, "inf:task:interrupt", json!([task_id])).await["ok"],
        false
    );
    assert_eq!(
        invoke(
            &mut ws,
            7,
            "inf:task:run",
            json!([task_id, "continue-task"])
        )
        .await["ok"],
        false
    );
    Ok(())
}

#[tokio::test]
async fn thread_paging_handles_tied_timestamps_and_double_before() -> anyhow::Result<()> {
    let home = Home::start(None);
    home.service
        .run_with_service(|coordinator, _| {
            for idx in ["tie-1", "tie-2", "tie-3"] {
                orbist_engine::work::submit_at(
                    coordinator,
                    "local",
                    &orbist_protocol::Command::Ask {
                        request: orbist_protocol::RequestId(idx.to_owned()),
                        target: NavigationTarget::Global,
                        capture: orbist_protocol::Capture::Typed(idx.to_owned()),
                    },
                    Some(1_700_000_000_000),
                )
                .unwrap();
            }
        })
        .unwrap();

    let mut ws = Handset::new().native(&home).await;
    let p1 = invoke(&mut ws, 1, "inf:conversation:thread", json!([{"limit":1}])).await;
    assert_eq!(p1["value"]["more"], true);
    let r1 = &p1["value"]["rounds"][0];
    let id1 = r1["id"].as_str().unwrap().to_owned();
    let at1 = r1["at"].as_f64().unwrap();

    let p2 = invoke(
        &mut ws,
        2,
        "inf:conversation:thread",
        json!([{"limit":1,"before":{"at":at1,"id":id1}}]),
    )
    .await;
    assert_eq!(p2["value"]["more"], true);
    let r2 = &p2["value"]["rounds"][0];
    let id2 = r2["id"].as_str().unwrap().to_owned();
    assert!(id1 > id2);

    let p3 = invoke(
        &mut ws,
        3,
        "inf:conversation:thread",
        json!([{"limit":5,"before":{"at":at1,"id":id2}}]),
    )
    .await;
    assert_eq!(p3["value"]["more"], false);
    let r3 = p3["value"]["rounds"].as_array().unwrap();
    assert_eq!(r3.len(), 1);
    let id3 = r3[0]["id"].as_str().unwrap().to_owned();
    assert!(id2 > id3);
    Ok(())
}

#[tokio::test]
async fn stale_project_warm_up_reads_fail_closed_and_reject_malformed_types() -> anyhow::Result<()>
{
    let home = Home::start(Some("read line\nexec /bin/sleep 30\n"));
    let mut ws = Handset::new().native(&home).await;
    assert_eq!(
        invoke(
            &mut ws,
            1,
            "inf:converse",
            json!([{"text":"active global work","images":[],"key":"g-1"}])
        )
        .await["value"]["ok"],
        true
    );

    let turn = invoke(
        &mut ws,
        2,
        "inf:conversation:last-turn",
        json!([{"projectId":"project/999"}]),
    )
    .await;
    assert_eq!(turn["ok"], true);
    assert!(turn["value"].is_null());

    let state = invoke(
        &mut ws,
        3,
        "inf:conversation:state",
        json!([{"projectId":"project/999"}]),
    )
    .await;
    assert_eq!(state["ok"], true);
    assert_eq!(state["value"], json!({"busy": false}));

    let thread = invoke(
        &mut ws,
        4,
        "inf:conversation:thread",
        json!([{"projectId":"project/999","limit":10}]),
    )
    .await;
    assert_eq!(thread["ok"], false);

    let ask = invoke(
        &mut ws,
        5,
        "inf:converse",
        json!([{"text":"should fail","focusedProjectId":"project/999","key":"g-2"}]),
    )
    .await;
    assert_eq!(ask["ok"], false);

    for (idx, bad) in [json!(7), json!(""), Value::Null, json!(["project/1"])]
        .into_iter()
        .enumerate()
    {
        let base = (idx as u64 + 1) * 10;
        assert_eq!(
            invoke(
                &mut ws,
                base,
                "inf:conversation:last-turn",
                json!([{"projectId":bad}])
            )
            .await["ok"],
            false
        );
        assert_eq!(
            invoke(
                &mut ws,
                base + 1,
                "inf:conversation:state",
                json!([{"projectId":bad}])
            )
            .await["ok"],
            false
        );
        assert_eq!(
            invoke(
                &mut ws,
                base + 2,
                "inf:conversation:thread",
                json!([{"projectId":bad,"limit":5}])
            )
            .await["ok"],
            false
        );
    }
    Ok(())
}

#[tokio::test]
async fn new_grant_for_same_phone_does_not_inherit_old_request_keys() -> anyhow::Result<()> {
    let home = Home::start(None);
    let handset = Handset::new();
    let mut ws1 = handset.native(&home).await;
    assert_eq!(
        invoke(
            &mut ws1,
            1,
            "inf:converse",
            json!([{"text":"first pairing ask","images":[],"key":"same-key"}])
        )
        .await["value"]["ok"],
        true
    );
    drop(ws1);

    let pin = orbist_mobile::tls::pin(&handset.certificate)?;
    assert_eq!(
        home.local(LocalRequest::RemovePhone { device: pin }).await,
        LocalReply::Done
    );

    let mut ws2 = handset.native(&home).await;
    let second = invoke(
        &mut ws2,
        2,
        "inf:converse",
        json!([{"text":"second pairing ask","images":[],"key":"same-key"}]),
    )
    .await;
    assert_eq!(second["value"]["ok"], true);
    let tasks = board(&mut ws2).await;
    assert_eq!(tasks.len(), 2);
    Ok(())
}

#[tokio::test]
async fn legacy_no_date_round_keeps_stable_order_after_starting() -> anyhow::Result<()> {
    let home = Home::start(Some("read line\nexec /bin/sleep 30\n"));
    home.service
        .run_with_service(move |home, _| {
            for idx in ["legacy-1", "legacy-2"] {
                orbist_engine::work::submit(
                    home,
                    "local",
                    &orbist_protocol::Command::Ask {
                        request: orbist_protocol::RequestId(idx.to_owned()),
                        target: NavigationTarget::Global,
                        capture: orbist_protocol::Capture::Typed(idx.to_owned()),
                    },
                )
                .unwrap();
            }
        })
        .unwrap();

    let mut ws = Handset::new().native(&home).await;
    let p1 = invoke(&mut ws, 1, "inf:conversation:thread", json!([{"limit":1}])).await;
    let r1 = &p1["value"]["rounds"][0];
    let id1 = r1["id"].as_str().unwrap().to_owned();
    assert_eq!(r1["at"], 0);

    let start_id = "t1".to_owned();
    assert_ne!(start_id, id1);
    home.service
        .run_with_service(move |home, _| {
            orbist_engine::desktop::queue_run(home, &start_id).unwrap();
        })
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let tasks = board(&mut ws).await;
        if tasks
            .iter()
            .any(|t| t["id"] == "t1" && t["startedAt"].as_u64().is_some_and(|s| s > 0))
        {
            break;
        }
        assert!(Instant::now() < deadline, "{tasks:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let p2 = invoke(
        &mut ws,
        2,
        "inf:conversation:thread",
        json!([{"limit":1,"before":{"at":0,"id":id1}}]),
    )
    .await;
    let r2 = p2["value"]["rounds"].as_array().unwrap();
    assert_eq!(r2.len(), 1);
    assert_ne!(r2[0]["id"], id1);
    assert_eq!(r2[0]["at"], 0);
    Ok(())
}

#[tokio::test]
async fn multiline_text_and_literal_marker_with_photos_preserved_and_paths_hidden()
-> anyhow::Result<()> {
    let home = Home::start(None);
    let mut ws = Handset::new().native(&home).await;
    let jpeg = STANDARD.encode([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10]);
    let text = "line one\nline two\n\nPhotos from the phone:\nnot a path";
    assert_eq!(
        invoke(
            &mut ws,
            1,
            "inf:converse",
            json!([{"text":text,"images":[{"mimeType":"image/jpeg","data":jpeg,"name":"p.jpg"}],"key":"multi-1"}])
        )
        .await["value"]["ok"],
        true
    );

    let thread = invoke(&mut ws, 2, "inf:conversation:thread", json!([{"limit":5}])).await;
    let you_thread = thread["value"]["rounds"][0]["you"].as_str().unwrap();
    assert_eq!(you_thread, text);
    assert!(!you_thread.contains("phone/photos"));

    let last = invoke(&mut ws, 3, "inf:conversation:last-turn", json!([])).await;
    let you_last = last["value"]["you"].as_str().unwrap();
    assert_eq!(you_last, text);
    assert!(!you_last.contains("phone/photos"));

    let tasks = board(&mut ws).await;
    assert_eq!(tasks[0]["goal"], text);
    assert!(!tasks[0]["title"].as_str().unwrap().contains("phone/photos"));

    let id = tasks[0]["id"].as_str().unwrap().to_owned();
    home.service
        .run_with_service(move |home, _| {
            orbist_engine::desktop::record_turn(
                home,
                &id,
                &orbist_engine::desktop::Turn {
                    message: "checked".into(),
                    tokens: 0,
                    duration_ms: 0,
                    calls: vec![],
                },
            )
            .unwrap();
        })
        .unwrap();
    let detail = invoke(&mut ws, 4, "inf:tasks:detail", json!([tasks[0]["id"]])).await;
    assert_eq!(detail["value"]["activityLog"][0]["at"], 0);
    Ok(())
}

#[tokio::test]
async fn nonconversation_change_does_not_emit_firstmate_reply() -> anyhow::Result<()> {
    let home = Home::start(None);
    let mut ws = Handset::new().native(&home).await;
    let project_dir = home.folder.path().join("garden");
    fs::create_dir_all(&project_dir)?;
    assert_eq!(
        home.local(LocalRequest::AddProject {
            folder: project_dir.to_string_lossy().into_owned(),
            goal: "Grow".into(),
        })
        .await,
        LocalReply::Done
    );

    let mut saw_board = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text)))) =
            tokio::time::timeout(
                Duration::from_millis(300),
                futures_util::StreamExt::next(&mut ws),
            )
            .await
        else {
            if saw_board {
                break;
            }
            continue;
        };
        let frame: Value = serde_json::from_str(&text)?;
        if frame["t"] == "push" && frame["channel"] == "inf:tasks" {
            saw_board = true;
        }
        assert_ne!(
            frame["payload"]["type"], "firstmate_reply",
            "unexpected firstmate_reply on nonconversation change: {frame}"
        );
    }
    assert!(saw_board);
    Ok(())
}
async fn closing_code(ws: &mut Socket, wait: Duration) -> anyhow::Result<Option<u16>> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let Ok(next) = tokio::time::timeout_at(deadline, futures_util::StreamExt::next(ws)).await
        else {
            return Ok(None);
        };
        match next {
            None | Some(Err(_)) => return Ok(None),
            Some(Ok(tokio_tungstenite::tungstenite::Message::Close(close))) => {
                return Ok(Some(close.map_or(1005, |close| u16::from(close.code))));
            }
            Some(Ok(frame)) if frame.is_text() => {
                let frame: Value = serde_json::from_str(frame.to_text()?)?;
                anyhow::ensure!(
                    frame["t"] != "unpaired",
                    "an unavailable home sent unpaired"
                );
            }
            Some(Ok(_)) => {}
        }
    }
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn a_closed_job_queue_never_unpairs_an_open_phone_socket() -> anyhow::Result<()> {
    let home = Home::start(None);
    let (pin, code) = home.link().await;
    let state = home.state();
    let views = home
        .service
        .run_with_service(|_, service| service.views())
        .ok_or_else(|| anyhow::anyhow!("no views"))?;
    let whois: super::Whois = Arc::new(|_| Box::pin(async { None }));
    let started = super::listen::start(
        &state,
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        views,
        whois,
        None,
    )
    .await?;
    assert!(started.pin == pin, "the listener serves another identity");
    let address = started.address;
    let mut jobs = started.jobs;
    let Home {
        folder: _folder,
        service,
        address: door,
        ..
    } = home;
    let service = Arc::new(service);
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let forwarder = {
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            let forward = async {
                while let Some(job) = jobs.recv().await {
                    let service = Arc::clone(&service);
                    tokio::task::spawn_blocking(move || service.run_with_service(job))
                        .await
                        .ok();
                }
            };
            tokio::select! {
                () = forward => {}
                _ = stopped => {}
            }
        })
    };
    let phone = Handset::new();
    let paired = phone.pair(address, &pin, &code).await?;
    assert!(paired.starts_with("HTTP/1.1 201"), "pairing failed");
    let device = tls::pin(&phone.certificate)?;
    let grant = {
        let device = device.clone();
        service
            .run(move |home| {
                super::phone(home, &device)
                    .ok()
                    .flatten()
                    .map(|known| known.grant)
            })
            .flatten()
            .ok_or_else(|| anyhow::anyhow!("not paired"))?
    };
    let hello = json!({"t":"hello","as":"view","system":"android","protocolVersion":"16.0.0"});
    let mut idle = phone.connect(address, &pin).await?;
    assert_eq!(exchange(&mut idle, hello.clone()).await?["t"], "welcome");
    let mut asking = phone.connect(address, &pin).await?;
    assert_eq!(exchange(&mut asking, hello.clone()).await?["t"], "welcome");
    stop.send(()).ok();
    forwarder.await?;
    futures_util::SinkExt::send(
        &mut asking,
        tokio_tungstenite::tungstenite::Message::text(
            json!({"t":"invoke","id":1,"channel":"inf:tasks:board","args":[]}).to_string(),
        ),
    )
    .await?;
    assert_ne!(
        closing_code(&mut asking, Duration::from_secs(5)).await?,
        Some(4401)
    );
    assert_ne!(
        closing_code(&mut idle, Duration::from_secs(5)).await?,
        Some(4401)
    );
    let kept = {
        let device = device.clone();
        service
            .run(move |home| {
                super::phone(home, &device)
                    .ok()
                    .flatten()
                    .map(|known| known.grant)
            })
            .flatten()
    };
    assert!(
        kept.as_deref() == Some(grant.as_str()),
        "the grant was lost while the job queue was closed"
    );
    let mut again = phone.connect(door, &pin).await?;
    assert_eq!(exchange(&mut again, hello).await?["t"], "welcome");
    assert_eq!(
        call(&state, &LocalRequest::RemovePhone { device }).await?,
        LocalReply::Done
    );
    assert_eq!(
        closing_code(&mut again, Duration::from_secs(5)).await?,
        Some(4401)
    );
    Ok(())
}

fn voters(dir: &std::path::Path) -> [Link; 3] {
    let topology = Topology {
        data_voters: vec!["a".into(), "b".into()],
        witness: Some("w".into()),
    };
    ["a", "b", "w"].map(|id| {
        let store = Store::open(&dir.join(id)).unwrap();
        Link::new(Replica::open(id, store, topology.clone()).unwrap())
    })
}

fn leading(dir: &std::path::Path, node: &Link, peers: [&Link; 2]) -> (Coordinator, Service) {
    let id = node.lock().id().to_owned();
    let identity = PeerIdentity {
        node_key: NodeKey(id.clone()),
        tailnet_id: TailnetId("local".into()),
        device_name: id.clone(),
    };
    let peers: Vec<Link> = peers.into_iter().cloned().collect();
    node.confirm(&peers);
    let store = Staged::new(Replicated::new(node.clone(), peers));
    let batch = store.batch();
    let mut home =
        Coordinator::restore(identity, SocketAddr::from(([127, 0, 0, 1], 0)), store).unwrap();
    let actions = ToolServer {
        program: "true".into(),
        arguments: Vec::new(),
    };
    let (service, _) = Service::start(
        &mut home,
        dir.join(format!("{id}-data")),
        Programs::none(),
        actions,
        batch,
        crate::service::cloud::Runtime::default(),
    )
    .unwrap();
    (home, service)
}

fn paired(home: &mut Coordinator) {
    super::save(
        home,
        &super::Phone {
            pin: "mobile".into(),
            grant: "first".into(),
            name: "phone".into(),
            system: PhoneSystem::Android,
            node: None,
            push: None,
            approve_identity: false,
        },
    )
    .unwrap();
}

fn ask_from_phone(home: &mut Coordinator, service: &mut Service) -> String {
    let PhoneReply::Accepted { task } =
        super::serve(home, service, "mobile", message("ask", "plan", vec![]))
    else {
        panic!("expected a task")
    };
    task
}

#[test]
fn takeover_keeps_phone_question_until_a_data_copy_confirms_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let [a, b, w] = voters(dir.path());
    let (mut home, mut service) = leading(dir.path(), &a, [&b, &w]);
    paired(&mut home);
    let task = ask_from_phone(&mut home, &mut service);
    work::block(&mut home, &task, "continue?").unwrap();
    let answer = || PhoneRequest::Answer {
        key: "reply".into(),
        task: task.clone(),
        question: "continue?".into(),
        answer: "yes".into(),
    };
    let pending = |home: &mut Coordinator| {
        super::view_of(home, None)
            .unwrap()
            .cards
            .iter()
            .any(|card| card.task == task && card.update == "continue?")
    };
    assert!(pending(&mut home));
    let (confirmed, held) = b.lock().copy_status();
    assert!(confirmed.is_some() && !held);
    a.sever();
    assert_eq!(b.lock().campaign(&mut [w.clone()]).unwrap(), 2);
    let (mut next, mut successor) = leading(dir.path(), &b, [&a, &w]);
    assert!(pending(&mut next));
    refused_as(
        &super::serve(&mut next, &mut successor, "mobile", answer()),
        PhoneRefusal::Request,
    );
    let view = desktop::fleet::view(&next, 0).unwrap();
    assert_eq!(view.authority, Some(2));
    assert_eq!(view.last_confirmed_ms, confirmed);
    assert!(view.waiting_for_copy);
    assert!(pending(&mut next));
    a.restore();
    b.lock().replicate(&mut [a.clone(), w]).unwrap();
    assert_eq!(home.authority_generation(), None);
    refused_as(
        &super::serve(&mut home, &mut service, "mobile", answer()),
        PhoneRefusal::Request,
    );
    assert_eq!(
        super::serve(&mut next, &mut successor, "mobile", answer()),
        PhoneReply::Done
    );
    assert!(!pending(&mut next));
    assert_eq!(desktop::decisions(&next).unwrap().len(), 1);
    assert!(!desktop::fleet::view(&next, 0).unwrap().waiting_for_copy);
}

#[tokio::test]
async fn suspended_home_fences_replies_streams_push_approvals_and_actions() {
    use crate::service::Report;
    use orbist_engine::execution::Ask;
    use orbist_protocol::Refusal;
    use std::sync::mpsc::channel;

    let dir = tempfile::tempdir().unwrap();
    let [a, b, w] = voters(dir.path());
    let (mut home, mut service) = leading(dir.path(), &a, [&b, &w]);
    paired(&mut home);
    assert_eq!(
        super::serve(
            &mut home,
            &mut service,
            "mobile",
            PhoneRequest::Push {
                registration: Some(registration(2))
            }
        ),
        PhoneReply::PushKept { kept: true }
    );
    let relay = Arc::new(Recording::default());
    let (jobs, mut pending) = tokio::sync::mpsc::channel(1);
    let notify = tokio::spawn(super::push::notify(jobs, service.views(), relay.clone()));
    pending.recv().await.unwrap()(&mut home, &mut service);
    let task = ask_from_phone(&mut home, &mut service);
    pending.recv().await.unwrap()(&mut home, &mut service);
    let push = tokio::time::timeout(Duration::from_secs(10), pending.recv())
        .await
        .unwrap()
        .unwrap();
    let (permit, allowed) = channel();
    service.take(&mut home, Report::Authorize(task.clone(), permit));
    assert_eq!(allowed.try_recv(), Ok(Ok(())));
    let views = service.views();
    let term = views.borrow().fleet.authority;
    assert_eq!(term, Some(1));
    work::block(&mut home, &task, "late question").unwrap();
    let (reply, mut received) = tokio::sync::oneshot::channel();
    let (decision, approval) = channel();
    let ask = Report::Ask(
        task.clone(),
        Ask {
            tool: "write".into(),
            detail: "late".into(),
        },
        decision,
    );
    let (effect, result) = channel();
    let action = Report::Authorize(task, effect);
    a.sever();
    assert_eq!(b.lock().campaign(&mut [w.clone()]).unwrap(), 2);
    assert_eq!(home.authority_generation(), Some(1));
    assert!(!a.confirm(&[b, w]));
    let (calls, mut queue) = tokio::sync::mpsc::channel(1);
    let queued = crate::local::confirm_output(&calls, term, crate::service::cloud::Caller::owner());
    let (confirmation, ()) = tokio::join!(queued, async {
        let (request, answer, caller, _) = queue.recv().await.unwrap();
        service.handle_as(&mut home, request, answer, &caller);
    });
    assert!(confirmation.is_err());
    push(&mut home, &mut service);
    drop(pending);
    notify.await.unwrap();
    assert!(relay.posts.lock().unwrap().is_empty());
    service.take(&mut home, action);
    assert_eq!(result.try_recv(), Ok(Err(Refusal::StaleGeneration)));
    service.take(&mut home, ask);
    assert_eq!(approval.try_recv(), Ok(false));
    assert_eq!(desktop::pending_approvals(&home).unwrap(), []);
    service.handle(&mut home, LocalRequest::View, reply);
    assert!(matches!(
        received.try_recv(),
        Ok(LocalReply::Refused { .. })
    ));
    service.advance(&mut home);
    assert!(!views.has_changed().unwrap());
}

#[test]
fn re_elected_home_publishes_only_through_a_service_started_for_its_new_term() {
    let dir = tempfile::tempdir().unwrap();
    let [a, b, w] = voters(dir.path());
    let (mut first, mut stale) = leading(dir.path(), &a, [&b, &w]);
    let view = |home: &mut Coordinator, service: &mut Service| {
        let (reply, mut received) = tokio::sync::oneshot::channel();
        service.handle(home, LocalRequest::View, reply);
        received.try_recv().unwrap()
    };
    assert!(!matches!(
        view(&mut first, &mut stale),
        LocalReply::Refused { .. }
    ));
    a.sever();
    assert_eq!(b.lock().campaign(&mut [w.clone()]).unwrap(), 2);
    a.restore();
    b.lock().replicate(&mut [a.clone(), w.clone()]).unwrap();
    assert_eq!(a.lock().authority(), None);
    b.sever();
    assert_eq!(a.lock().campaign(&mut [w.clone()]).unwrap(), 3);
    assert_eq!(first.authority_generation(), Some(3));
    assert!(matches!(
        view(&mut first, &mut stale),
        LocalReply::Refused { .. }
    ));
    drop((first, stale));
    let (mut next, mut rebuilt) = leading(dir.path(), &a, [&b, &w]);
    assert_eq!(next.authority_generation(), Some(3));
    assert!(!matches!(
        view(&mut next, &mut rebuilt),
        LocalReply::Refused { .. }
    ));
}

async fn ask_phone(ws: &mut Socket, id: u64, channel: &str, args: Value) -> Value {
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio_tungstenite::tungstenite::Message;

    ws.send(Message::text(
        json!({"t": "ask", "id": id, "channel": channel, "args": args}).to_string(),
    ))
    .await
    .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(10), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(reply.to_text().unwrap()).unwrap()
}

#[tokio::test]
async fn active_home_checks_phone_auth_and_refuses_takeover() {
    let home = Home::start(None);
    let (pin, code) = home.link().await;
    let rogue = Handset::new();
    let rogue_err = tokio_tungstenite::client_async(
        format!("wss://{}/phone", home.address),
        rogue.dial(home.address, &pin).await.unwrap(),
    )
    .await
    .expect_err("unpaired phone must be rejected on /phone");
    assert!(
        rogue_err.to_string().contains("403"),
        "expected HTTP 403 on unpaired /phone upgrade: {rogue_err}"
    );

    let paired_handset = Handset::new();
    let paired_reply = paired_handset
        .pair(home.address, &pin, &code)
        .await
        .unwrap();
    assert!(paired_reply.starts_with("HTTP/1.1 201"));
    let (mut phone_ws, _) = tokio_tungstenite::client_async(
        format!("wss://{}/phone", home.address),
        paired_handset.dial(home.address, &pin).await.unwrap(),
    )
    .await
    .expect("paired phone connects to /phone");
    let offer = ask_phone(&mut phone_ws, 1, "inf:standby:offer", json!([])).await;
    assert_eq!(offer["t"], "answer");
    assert_eq!(offer["value"]["home"]["contact"], "in-reach");
    let refused = ask_phone(
        &mut phone_ws,
        2,
        "inf:standby:take-over",
        json!([{"id": "takeover-active-1"}]),
    )
    .await;
    assert_eq!(refused["value"]["state"], "refused");
    drop(home);
}

#[tokio::test]
async fn standby_phone_route_checks_auth_offer_and_idempotent_takeover() {
    let dir = tempfile::tempdir().unwrap();
    let [a, b] = ["a", "b"].map(|id| {
        Link::new(
            Replica::open(
                id,
                Store::open(&dir.path().join(id)).unwrap(),
                Topology {
                    data_voters: vec!["a".into(), "b".into()],
                    witness: None,
                },
            )
            .unwrap(),
        )
    });
    assert!(a.confirm(std::slice::from_ref(&b)));
    let primary_dir = dir.path().join("primary-phone");
    let primary_whois: super::Whois = Arc::new(|_| Box::pin(async { None }));
    let (primary_service, primary_addr) = Embedded::start_with_phone_durable(
        &primary_dir,
        Programs::none(),
        primary_whois.clone(),
        None,
        Replicated::new(a.clone(), vec![b.clone()]),
    )
    .unwrap();
    let invited = call(&primary_dir, &LocalRequest::InvitePhone)
        .await
        .unwrap();
    let LocalReply::Output(invite_out) = invited else {
        panic!("expected InvitePhone output: {invited:?}");
    };
    let link = invite_out["link"].as_str().unwrap().to_owned();
    let part = |name: &str| {
        link.split(['?', '&'])
            .find_map(|p| p.strip_prefix(name))
            .unwrap()
            .to_owned()
    };
    let phone2 = Handset::new();
    let pair2 = phone2
        .pair(primary_addr, &part("key="), &part("code="))
        .await
        .unwrap();
    assert!(pair2.starts_with("HTTP/1.1 201"));
    drop(primary_service);

    let standby_dir = dir.path().join("standby-phone");
    let (standby_service, standby_addr) = Embedded::start_with_phone_durable(
        &standby_dir,
        Programs::none(),
        primary_whois,
        None,
        Replicated::new(b.clone(), vec![a.clone()]),
    )
    .unwrap();
    let (_, standby_pin) = super::tls::load(&standby_dir).unwrap();
    let (mut standby_ws, _) = tokio_tungstenite::client_async(
        format!("wss://{standby_addr}/phone"),
        phone2.dial(standby_addr, &standby_pin).await.unwrap(),
    )
    .await
    .expect("replicated paired phone connects to standby /phone");

    let standby_offer = ask_phone(&mut standby_ws, 10, "inf:standby:offer", json!([])).await;
    assert_eq!(standby_offer["value"]["home"]["contact"], "lost");
    assert_eq!(standby_offer["value"]["ready"], true);

    let first = ask_phone(
        &mut standby_ws,
        11,
        "inf:standby:take-over",
        json!([{"id": "takeover-key-1"}]),
    )
    .await;
    assert_eq!(first["t"], "answer");
    assert_eq!(first["value"]["state"], "started");
    assert!(b.lock().authority().is_some());
    assert!(a.lock().authority().is_none());

    let replayed = ask_phone(
        &mut standby_ws,
        12,
        "inf:standby:take-over",
        json!([{"id": "takeover-key-1"}]),
    )
    .await;
    assert_eq!(replayed["value"], first["value"]);
    drop(standby_service);
}

#[tokio::test]
async fn advertised_phone_channels_check_grants_and_pause_durably() {
    let home = Home::start(None);
    home.service
        .run(|coordinator| {
            desktop::save_rule(
                coordinator,
                &desktop::Rule {
                    id: 0,
                    name: "Morning".into(),
                    project: None,
                    when: "hourly".into(),
                    what: "private".into(),
                    only_if: String::new(),
                    minutes: 60,
                    zone: "UTC".into(),
                    approved: None,
                },
            )
            .unwrap();
            work::configure_integration(
                coordinator,
                &work::Integration {
                    name: "calendar".into(),
                    external: true,
                    account: None,
                    command: None,
                    url: None,
                    actions: vec![],
                },
            )
            .unwrap();
        })
        .unwrap();
    let mut ws = Handset::new().native(&home).await;
    for channel in ["inf:knowledge:list", "inf:unknown"] {
        assert_eq!(
            invoke(&mut ws, 1, channel, json!([])).await["error"]["code"],
            "unsupported"
        );
    }
    assert_eq!(
        invoke(&mut ws, 2, "inf:devices:trust", json!([])).await["ok"],
        false
    );
    let list = invoke(&mut ws, 3, "inf:integrations:list", json!([])).await;
    assert_eq!(list["value"]["integrations"][0]["id"], "calendar");
    assert_eq!(
        invoke(&mut ws, 4, "inf:integrations:check", json!(["calendar"])).await["value"],
        list["value"]
    );
    let rules = invoke(&mut ws, 9, "inf:automation:list", json!([])).await;
    assert_eq!(rules["value"]["rules"][0]["name"], "Morning");
    assert!(!rules.to_string().contains("private"));
    for id in [5, 6] {
        assert_eq!(
            invoke(
                &mut ws,
                id,
                "inf:automation:pause-all",
                json!([{"key":"pause-1"}])
            )
            .await["ok"],
            true
        );
    }
    assert_eq!(
        invoke(&mut ws, 7, "inf:automation:list", json!([])).await["value"]["paused"],
        true
    );
}

#[tokio::test]
async fn trusted_phone_reconnects_to_revoke_a_lost_device_before_replay() -> anyhow::Result<()> {
    use orbist_cloud::{Id, PrivateKey};
    use orbist_mobile::outbox::{Action, Outbox, Status};
    use orbist_protocol::cloud::Change;

    let folder = tempfile::tempdir()?;
    let state = folder.path().join("state");
    fs::create_dir_all(&state)?;
    let device = Id::new(7)?;
    let mut cloud = crate::CloudRuntime::open(&state)?;
    let public = serde_json::to_string(&PrivateKey::generate().public())?;
    let challenge = cloud
        .offer_device(device, &public, "reader", "tablet", u64::MAX)
        .map_err(anyhow::Error::msg)?;
    drop(cloud);
    let start = || {
        Embedded::start_with_phone_durable(
            &state,
            Programs::none(),
            Arc::new(|_| Box::pin(async { None })),
            None,
            Store::open(&state.join("home.redb")).unwrap(),
        )
    };
    let (service, address) = start()?;
    let LocalReply::Output(invitation) = call(&state, &LocalRequest::InvitePhone).await? else {
        anyhow::bail!("missing invitation")
    };
    let part = |name: &str| {
        invitation["link"]
            .as_str()
            .unwrap()
            .split(['?', '&'])
            .find_map(|p| p.strip_prefix(name))
            .unwrap()
            .to_owned()
    };
    let phone = Handset::new();
    let pin = part("key=");
    assert!(
        phone
            .pair(address, &pin, &part("code="))
            .await?
            .starts_with("HTTP/1.1 201")
    );
    let hello = json!({"t":"hello","as":"view","system":"android","protocolVersion":"16.0.0"});
    let mut socket = phone.connect(address, &pin).await?;
    let paired = exchange(&mut socket, hello.clone()).await?;
    assert_eq!(
        invoke(&mut socket, 1, "inf:devices:trust", json!([])).await["ok"],
        false
    );
    assert_eq!(
        call(
            &state,
            &LocalRequest::SetPhoneApprover {
                pin: tls::pin(&phone.certificate)?,
                enabled: true
            }
        )
        .await?,
        LocalReply::Done
    );
    let trust = invoke(&mut socket, 2, "inf:devices:trust", json!([])).await;
    let approve = json!([{"key":"approve","revision":trust["value"]["revision"],"device":"7","challenge":challenge.get().to_string()}]);
    assert_eq!(
        invoke(&mut socket, 3, "inf:devices:approve", approve).await["ok"],
        true
    );
    let list = invoke(&mut socket, 4, "inf:devices:trust", json!([])).await;
    assert_eq!(list["value"]["devices"][0]["name"], "tablet");
    drop(socket);
    drop(service);

    let mut pending = Outbox::open(folder.path(), "workspace", "manager", &[3; 32])?;
    pending.queue("lost-7", Action::Revoke("tablet".into()))?;
    assert_eq!(pending.status("lost-7"), Some(Status::Pending));
    let revoke = json!([{"key":"lost-7","device":"7","revision":list["value"]["revision"]}]);
    let (_service, address) = start()?;
    let mut socket = phone.connect(address, &pin).await?;
    let welcome = exchange(&mut socket, hello).await?;
    assert_eq!(welcome["orbistPairingId"], paired["orbistPairingId"]);
    for id in [5, 6] {
        assert_eq!(
            invoke(&mut socket, id, "inf:devices:revoke", revoke.clone()).await["ok"],
            true
        );
    }
    let LocalReply::View(view) = call(&state, &LocalRequest::View).await? else {
        anyhow::bail!("missing view")
    };
    let cloud = view.cloud.as_deref().unwrap();
    assert!(cloud.devices.iter().all(|d| d.id != device));
    let replay = LocalRequest::QueueMobile(Change::new(cloud, device)).keyed("lost-ask".into());
    assert!(matches!(
        call(&state, &replay).await?,
        LocalReply::Refused { .. }
    ));
    Ok(())
}

#[tokio::test]
async fn pin_and_unpin_notes_persist_across_restart_and_sync_to_phone() {
    let home = Home::start(None);
    let handset = Handset::new();
    let mut phone = handset.joined(&home).await;
    let note = orbist_protocol::PinnedNoteView {
        id: "note-t1".into(),
        task: "t1".into(),
        mate: "global".into(),
        title: "Fix login".into(),
        summary: "Updated session cookie handling".into(),
        links: vec!["https://example.com/pr/42".into()],
        files: vec!["src/auth.rs".into()],
        pr: Some("#42".into()),
    };
    assert_eq!(
        home.local(LocalRequest::PinNote { note: note.clone() })
            .await,
        LocalReply::Done
    );
    let synced = phone.until(|view| view.pinned_notes.contains(&note)).await;
    assert_eq!(synced.pinned_notes, vec![note.clone()]);

    let state = home.state();
    drop(phone);
    drop(home.service);
    let restarted = Embedded::start(&state, Programs::none()).unwrap();
    let LocalReply::View(local_after) = call(&state, &LocalRequest::View).await.unwrap() else {
        panic!("expected view after restart");
    };
    assert_eq!(local_after.pinned_notes, vec![note.clone()]);
    assert_eq!(
        call(
            &state,
            &LocalRequest::UnpinNote {
                id: "note-t1".into(),
            },
        )
        .await
        .unwrap(),
        LocalReply::Done
    );
    let LocalReply::View(unpinned) = call(&state, &LocalRequest::View).await.unwrap() else {
        panic!("expected view after unpin");
    };
    assert_eq!(
        unpinned.pinned_notes,
        [] as [orbist_protocol::PinnedNoteView; 0]
    );
    drop(restarted);
}

#[test]
fn phone_diagnostic_rechecks_enrollment_after_restart() {
    use super::{Phone, diagnostics, remove, save, serve};
    use orbist_engine::execution::disclosure::UsageLog;
    use orbist_protocol::PhoneDiagnostic;

    let make_phone = |pin: &str, grant: &str, name: &str, system: PhoneSystem| Phone {
        pin: pin.to_owned(),
        grant: grant.to_owned(),
        name: name.to_owned(),
        system,
        node: None,
        push: None,
        approve_identity: false,
    };
    let make_event = |name: &str, device: &str, level: Option<&str>, at: u64| PhoneDiagnostic {
        name: name.to_owned(),
        device: device.to_owned(),
        level: level.map(str::to_owned),
        version: "0.1.0".to_owned(),
        at,
    };

    let dir = tempfile::tempdir().unwrap();
    let phone_a = make_phone("phone-enrolled", "grant-a", "iPhone", PhoneSystem::Ios);
    let phone_b = make_phone("phone-revoked", "grant-b", "Pixel", PhoneSystem::Android);

    {
        let (mut home, mut service) = crate::service::tests::open(dir.path());
        save(&mut home, &phone_a).unwrap();
        save(&mut home, &phone_b).unwrap();

        let reply_a = serve(
            &mut home,
            &mut service,
            &phone_a.pin,
            PhoneRequest::Diagnostic {
                event: make_event("ios_launch", "iphone", None, 1_700_000_000_000),
            },
        );
        assert_eq!(reply_a, PhoneReply::Done);

        let reply_b = serve(
            &mut home,
            &mut service,
            &phone_b.pin,
            PhoneRequest::Diagnostic {
                event: make_event(
                    "ios_scene_level",
                    "android_phone",
                    Some("full"),
                    1_700_000_000_100,
                ),
            },
        );
        assert_eq!(reply_b, PhoneReply::Done);

        remove(&mut home, &phone_b.pin).unwrap();

        let refused = serve(
            &mut home,
            &mut service,
            &phone_b.pin,
            PhoneRequest::Diagnostic {
                event: make_event("ios_opened", "android_phone", None, 1_700_000_000_200),
            },
        );
        assert!(matches!(
            refused,
            PhoneReply::Refused {
                code: PhoneRefusal::Unpaired,
                ..
            }
        ));
    }

    let log = dir.path().join("diagnostics.jsonl");
    {
        let (home, _service) = crate::service::tests::open(dir.path());
        assert_eq!(diagnostics::list(&home).unwrap().len(), 1);
        assert!(!log.exists());
    }

    UsageLog::set_reporting(dir.path(), true).unwrap();
    std::fs::create_dir(&log).unwrap();
    let (mut home, mut service) = crate::service::tests::open(dir.path());
    assert_eq!(diagnostics::list(&home).unwrap().len(), 1);
    std::fs::remove_dir(&log).unwrap();
    service.advance(&mut home);
    assert!(diagnostics::list(&home).unwrap().is_empty());
    let sent = std::fs::read_to_string(log).unwrap();
    assert_eq!(sent.lines().count(), 1);
    assert!(sent.contains("iphone"));
    assert!(!sent.contains("android_phone"));
    assert!(!sent.contains("grant-a"));
}

#[test]
fn phone_diagnostic_discards_removed_and_repaired_grants() {
    use super::{Phone, diagnostics, remove, save};
    use orbist_engine::execution::{Scrubber, disclosure::UsageLog};

    for repair in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut home, _) = crate::service::tests::open(dir.path());
        let mut phone = Phone {
            pin: "phone".into(),
            grant: "old".into(),
            name: "Pixel".into(),
            system: PhoneSystem::Android,
            node: None,
            push: None,
            approve_identity: false,
        };
        save(&mut home, &phone).unwrap();
        let event = orbist_protocol::PhoneDiagnostic {
            name: "ios_launch".into(),
            device: "iphone".into(),
            level: None,
            version: "0.1.0".into(),
            at: 1_700_000_000_000,
        };
        assert!(diagnostics::accept(&mut home, &phone, event).unwrap());
        remove(&mut home, &phone.pin).unwrap();
        if repair {
            phone.grant = "new".into();
            save(&mut home, &phone).unwrap();
            UsageLog::set_reporting(dir.path(), true).unwrap();
        }
        let outcome = diagnostics::flush(
            &mut home,
            &UsageLog::settings(dir.path()),
            &Scrubber::new(std::iter::empty()).unwrap(),
            &mut UsageLog(dir.path().to_owned()),
        )
        .unwrap();
        assert_eq!(
            outcome,
            diagnostics::FlushOutcome {
                refused: 1,
                held: 0,
                delivered: 0
            }
        );
        assert!(diagnostics::list(&home).unwrap().is_empty());
        assert!(!dir.path().join("diagnostics.jsonl").exists());
    }
}
