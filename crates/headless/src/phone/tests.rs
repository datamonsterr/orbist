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
    assert_eq!(
        paired.ask(message("run", "run once", vec![])).await,
        PhoneReply::Done
    );
    assert_eq!(
        status(&paired.view().await, &task),
        Some(CrewStatus::Failed)
    );
    assert_eq!(fs::read_to_string(launches)?.lines().count(), 1);
    assert_eq!(
        home.service
            .run(move |home| home.check_caller(&task))
            .unwrap(),
        Err(orbist_protocol::Refusal::Revoked)
    );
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
        let (request, answer, caller) = queue.recv().await.unwrap();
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
