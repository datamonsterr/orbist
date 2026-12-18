#![allow(clippy::expect_used)]
#![cfg(unix)]

mod common;

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext};
use orbist_desktop::live::{Home, LiveWorkspace, service};
use orbist_desktop::model::{CrewState, Workspace};
use orbist_desktop::ui::Shell;
use orbist_engine::execution::Programs;

const BROKEN: &[&str] = &["--node", "tailnet-that-is-down"];
const STOPPED: &str = "The Orbist service stopped. Reconnecting…";

#[derive(Clone, Default)]
struct Services(Arc<Mutex<Vec<u32>>>);

impl Services {
    fn kill_latest(&self) {
        let latest = self.0.lock().expect("pids").last().copied();
        kill(latest.expect("a service"));
    }

    fn started(&self) -> usize {
        self.0.lock().expect("pids").len()
    }
}

struct Cleanup(Services);

impl Drop for Cleanup {
    fn drop(&mut self) {
        self.0
            .0
            .lock()
            .expect("pids")
            .iter()
            .copied()
            .for_each(kill);
    }
}

fn kill(id: u32) {
    Command::new("kill").arg(id.to_string()).status().ok();
}

fn start(data: &Path, services: &Services, first: &'static [&'static [&'static str]]) -> Rc<Home> {
    start_with(data, services, first, Vec::new())
}

fn start_with(
    data: &Path,
    services: &Services,
    first: &'static [&'static [&'static str]],
    extra: Vec<String>,
) -> Rc<Home> {
    let (folder, services) = (data.to_owned(), services.clone());
    let mut nodes = Some(first);
    Home::supervised(
        data,
        Box::new(move || {
            let nodes = nodes
                .take()
                .map_or_else(|| service::nodes(false, false), <[&[&str]]>::to_vec);
            let launched = service::launch(
                Path::new(env!("CARGO_BIN_EXE_orbist")),
                &["--headless", "coordinator"],
                &folder,
                &nodes,
                &extra.iter().map(String::as_str).collect::<Vec<_>>(),
            )?;
            services.0.lock().expect("pids").extend(launched.started);
            Ok(service::Found {
                directory: folder.clone(),
                fallback: launched.fallback,
                kind: service::ServiceKind::External,
            })
        }),
    )
    .expect("a client")
}

fn window<'a>(
    cx: &'a mut TestAppContext,
    home: &Rc<Home>,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    let (shell, cx) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(home))));
    common::press(cx, "enter");
    (shell, cx)
}

fn until(
    shell: &Entity<Shell>,
    cx: &mut VisualTestContext,
    ready: impl Fn(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        cx.update(|window, cx| shell.update(cx, |shell, cx| shell.tick(window, cx)));
        cx.run_until_parked();
        if ready(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "the window never got there");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn data(folder: &Path) -> PathBuf {
    let data = folder.join("data");
    std::fs::create_dir_all(&data).expect("a data folder");
    data
}

#[gpui::test]
fn a_service_that_does_not_answer_never_stalls_the_window(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let data = data(folder.path());
    let _silent = UnixListener::bind(data.join("local.sock")).expect("a silent service");
    let began = Instant::now();
    let home = Home::connect(&data, &data).expect("a client");
    let (shell, cx) = window(cx, &home);
    cx.update(|window, cx| shell.update(cx, |shell, cx| shell.tick(window, cx)));
    let workspace = LiveWorkspace::new(Rc::clone(&home));
    assert!(!workspace.ask("global", "anything"));
    workspace.save_draft("global", "half a thought");
    workspace.sources().projects();
    common::assert_seen(cx, &["Connecting to the Orbist service…"]);
    assert!(
        began.elapsed() < Duration::from_secs(30),
        "{:?}",
        began.elapsed()
    );
}

#[gpui::test]
fn a_killed_service_is_shown_as_gone_and_started_again(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let data = data(folder.path());
    let services = Services::default();
    let _cleanup = Cleanup(services.clone());
    let home = start(&data, &services, &[]);
    let deadline = Instant::now() + Duration::from_secs(300);
    while services.started() == 0 {
        assert!(Instant::now() < deadline, "no service");
        std::thread::sleep(Duration::from_millis(20));
    }
    home.settle();
    let (shell, cx) = window(cx, &home);
    services.kill_latest();
    until(&shell, cx, |cx| common::seen(cx, STOPPED));
    until(&shell, cx, |cx| !common::seen(cx, STOPPED));
    assert_eq!(services.started(), 2);
}

#[gpui::test]
fn a_tailnet_that_fails_is_told_and_can_be_retried(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let data = data(folder.path());
    let services = Services::default();
    let _cleanup = Cleanup(services.clone());
    let home = start(
        &data,
        &services,
        &[
            BROKEN,
            &["--node", "loopback", "--tailnet", "local", "--port", "0"],
        ],
    );
    let (shell, cx) = window(cx, &home);
    until(&shell, cx, |cx| common::seen(cx, "Retry"));
    let told = LiveWorkspace::new(Rc::clone(&home))
        .service()
        .expect("a notice")
        .text;
    assert!(told.starts_with("Could not join your tailnet: "), "{told}");
    assert!(told.contains("tailnet-that-is-down"), "{told}");
    common::assert_seen(cx, &[&told]);
    common::click(cx, "Retry");
    until(&shell, cx, |cx| !common::seen(cx, "Retry"));
    until(&shell, cx, |_| services.started() == 2);
}

fn signal(name: &str, id: u32) {
    Command::new("kill")
        .args([name, &id.to_string()])
        .status()
        .expect("a signal");
}

fn asked(home: &Rc<Home>) -> Vec<String> {
    LiveWorkspace::new(Rc::clone(home))
        .first_mates()
        .iter()
        .flat_map(|mate| mate.crew.iter().map(|crew| crew.title.clone()))
        .collect()
}

#[test]
fn a_write_still_queued_at_quit_is_applied_after_the_next_start() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let data = data(folder.path());
    let services = Services::default();
    let _cleanup = Cleanup(services.clone());
    let home = start(&data, &services, &[]);
    let deadline = Instant::now() + Duration::from_secs(300);
    while services.started() == 0 {
        assert!(Instant::now() < deadline, "no service");
        std::thread::sleep(Duration::from_millis(20));
    }
    home.settle();
    let first = *services.0.lock().expect("pids").last().expect("a service");
    signal("-STOP", first);
    let began = Instant::now();
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "publish the notes"));
    drop(home);
    assert!(
        began.elapsed() < Duration::from_secs(30),
        "{:?}",
        began.elapsed()
    );
    signal("-KILL", first);

    let home = start(&data, &services, &[]);
    while asked(&home).is_empty() {
        assert!(Instant::now() < deadline, "the ask was lost");
        home.settle();
        std::thread::sleep(Duration::from_millis(20));
    }
    home.settle();
    assert_eq!(asked(&home), ["publish the notes"]);
    let left = std::fs::read_to_string(data.join("outbox.json")).expect("an outbox");
    assert_eq!(left, "[]");
}

#[gpui::test]
fn retrying_with_work_running_asks_first_and_says_what_pauses(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let data = data(folder.path());
    let bin = folder.path().join("bin");
    std::fs::create_dir_all(&bin).expect("a bin folder");
    let agent = bin.join("claude");
    std::fs::write(
        &agent,
        "#!/bin/sh\n[ \"$1\" = --version ] && echo 9.9 && exit 0\nread line\nwhile read -r _; do :; done\n",
    )
    .expect("a fake agent");
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).expect("executable");
    let services = Services::default();
    let _cleanup = Cleanup(services.clone());
    let home = start_with(
        &data,
        &services,
        &[
            BROKEN,
            &["--node", "loopback", "--tailnet", "local", "--port", "0"],
        ],
        vec![
            "--confine-programs".to_owned(),
            bin.to_string_lossy().into_owned(),
        ],
    );
    let (shell, cx) = window(cx, &home);
    until(&shell, cx, |cx| common::seen(cx, "Retry"));
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "publish the notes"));
    let working = |home: &Rc<Home>| {
        LiveWorkspace::new(Rc::clone(home)).first_mates()[0]
            .crew
            .iter()
            .any(|crew| crew.state == CrewState::Working)
    };
    until(&shell, cx, |_| working(&home));
    let pauses =
        "Retrying restarts the service and pauses this work until it is back: publish the notes";

    common::click(cx, "Retry");
    common::assert_seen(cx, &[pauses, "Pause and retry", "Keep running"]);
    common::click(cx, "Keep running");
    assert!(!common::seen(cx, pauses));
    assert_eq!(services.started(), 1);

    common::press(cx, "alt-r");
    common::assert_seen(cx, &[pauses]);
    common::press(cx, "alt-r");
    until(&shell, cx, |_| services.started() == 2);
}

fn relay(mut from: UnixStream, to: &Path, dropping: &AtomicBool) {
    let mut length = [0; 4];
    if from.read_exact(&mut length).is_err() {
        return;
    }
    let mut frame = vec![0; usize::try_from(u32::from_be_bytes(length)).expect("a length")];
    from.read_exact(&mut frame).expect("a request");
    let keyed = frame.starts_with(br#"{"type":"keyed""#)
        || String::from_utf8_lossy(&frame).contains("publish the notes");
    if keyed && dropping.load(Ordering::SeqCst) {
        return;
    }
    let mut upstream = UnixStream::connect(to).expect("the service");
    upstream.write_all(&length).expect("a length");
    upstream.write_all(&frame).expect("a request");
    std::io::copy(&mut upstream, &mut from).ok();
}

#[gpui::test]
fn a_write_given_up_on_keeps_its_words_until_retried_or_discarded(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let _served = common::served::Served::new(&folder.path().join("served"), Programs::none());
    let proxy = folder.path().join("proxy");
    std::fs::create_dir_all(&proxy).expect("a proxy folder");
    let listener = UnixListener::bind(proxy.join("local.sock")).expect("a socket");
    let dropping = Arc::new(AtomicBool::new(true));
    let upstream = folder.path().join("served/home/local.sock");
    let flag = Arc::clone(&dropping);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (upstream, flag) = (upstream.clone(), Arc::clone(&flag));
            std::thread::spawn(move || relay(stream, &upstream, &flag));
        }
    });
    let data = folder.path().join("data");
    let home = Home::connect(&data, &proxy).expect("a client");
    let (shell, cx) = window(cx, &home);
    until(&shell, cx, |_| {
        LiveWorkspace::new(Rc::clone(&home)).ask("global", "publish the notes")
    });
    let unsent = "Not sent: publish the notes";

    until(&shell, cx, |cx| common::seen(cx, unsent));
    let kept = std::fs::read_to_string(data.join("outbox.json")).expect("an outbox");
    assert!(kept.contains("publish the notes"), "{kept}");
    common::click(cx, "Copy");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("publish the notes"));

    dropping.store(false, Ordering::SeqCst);
    common::click(cx, "Retry");
    until(&shell, cx, |cx| !common::seen(cx, unsent));
    until(&shell, cx, |_| {
        !LiveWorkspace::new(Rc::clone(&home)).first_mates()[0]
            .crew
            .is_empty()
    });

    dropping.store(true, Ordering::SeqCst);
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "publish the notes again"));
    let again = "Not sent: publish the notes again";
    until(&shell, cx, |cx| common::seen(cx, again));
    common::click(cx, "Discard");
    assert!(!common::seen(cx, again));
}

fn moved_proxy(
    mut from: UnixStream,
    to: &Path,
    moved: &AtomicBool,
    stop: &AtomicBool,
    views: &std::sync::atomic::AtomicUsize,
) {
    let mut length = [0; 4];
    if from.read_exact(&mut length).is_err() {
        return;
    }
    let size = usize::try_from(u32::from_be_bytes(length)).expect("a length");
    let mut frame = vec![0; size];
    if from.read_exact(&mut frame).is_err() {
        return;
    }
    let Ok(request) = serde_json::from_slice::<orbist_protocol::LocalRequest>(&frame) else {
        return;
    };
    if request == orbist_protocol::LocalRequest::Watch {
        while !moved.load(Ordering::SeqCst) && !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
        return;
    }
    if moved.load(Ordering::SeqCst) {
        if request == orbist_protocol::LocalRequest::View {
            views.fetch_add(1, Ordering::SeqCst);
        }
        let reply = orbist_protocol::LocalReply::Refused {
            reason: "not leader, current coordinator is studio".to_owned(),
        };
        let encoded = serde_json::to_vec(&reply).expect("encoded reply");
        let out_len = u32::try_from(encoded.len()).expect("reply length");
        from.write_all(&out_len.to_be_bytes()).ok();
        from.write_all(&encoded).ok();
        return;
    }
    let Ok(mut upstream) = UnixStream::connect(to) else {
        return;
    };
    upstream.write_all(&length).expect("a length");
    upstream.write_all(&frame).expect("a request");
    std::io::copy(&mut upstream, &mut from).ok();
}

#[gpui::test]
fn a_moved_home_shows_successor_offers_reconnect_and_backs_off(cx: &mut TestAppContext) {
    use std::sync::atomic::AtomicUsize;

    let folder = tempfile::tempdir().expect("a temporary folder");
    let studio_root = folder.path().join("studio");
    let _served = common::served::Served::new(&studio_root, Programs::none());
    let studio_dir = studio_root.join("home");
    let old_dir = folder.path().join("old");
    std::fs::create_dir_all(&old_dir).expect("an old home folder");
    let listener = UnixListener::bind(old_dir.join("local.sock")).expect("a socket");
    listener.set_nonblocking(true).expect("nonblocking");

    let moved = Arc::new(AtomicBool::new(false));
    let follow = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let views = Arc::new(AtomicUsize::new(0));

    let moved_srv = Arc::clone(&moved);
    let stop_srv = Arc::clone(&stop);
    let views_srv = Arc::clone(&views);
    let upstream = studio_dir.join("local.sock");
    let server = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let (upstream, moved, stop, views) = (
                        upstream.clone(),
                        Arc::clone(&moved_srv),
                        Arc::clone(&stop_srv),
                        Arc::clone(&views_srv),
                    );
                    std::thread::spawn(move || {
                        moved_proxy(stream, &upstream, &moved, &stop, &views);
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let data = data(folder.path());
    let follow_start = Arc::clone(&follow);
    let home = Home::supervised(
        &data,
        Box::new(move || {
            let directory = if follow_start.load(Ordering::SeqCst) {
                studio_dir.clone()
            } else {
                old_dir.clone()
            };
            Ok(service::Found {
                directory,
                fallback: None,
                kind: service::ServiceKind::External,
            })
        }),
    )
    .expect("a client");
    home.settle();
    let (shell, cx) = window(cx, &home);
    assert!(!common::seen(cx, STOPPED));

    moved.store(true, Ordering::SeqCst);
    until(&shell, cx, |cx| common::seen(cx, "Home moved to studio"));
    common::assert_seen(cx, &["Home moved to studio", "Reconnect"]);
    assert!(!common::seen(cx, STOPPED));

    let before = views.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        views.load(Ordering::SeqCst),
        before,
        "moved home must back off instead of polling View in a tight loop"
    );

    follow.store(true, Ordering::SeqCst);
    common::click(cx, "Reconnect");
    until(&shell, cx, |cx| !common::seen(cx, "Home moved to studio"));
    assert!(!common::seen(cx, "Connect to your other computer"));
    assert!(!common::seen(cx, STOPPED));

    stop.store(true, Ordering::SeqCst);
    drop(shell);
    drop(home);
    server.join().ok();
}
