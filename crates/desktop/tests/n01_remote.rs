#![allow(clippy::expect_used)]
#![cfg(unix)]

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use common::{assert_seen, open_with, press, type_into};
use gpui::TestAppContext;
use orbist_desktop::live::service::{self, Found};
use orbist_desktop::live::{Home, LiveWorkspace};
use orbist_desktop::pages::SettingsTab;
use orbist_desktop::sources::{DeviceSource, ProjectSource};
use orbist_protocol::{DesktopRequest, LocalRequest};

const PROGRAM: &str = env!("CARGO_BIN_EXE_orbist");
const PATIENCE: Duration = Duration::from_secs(120);

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

struct Stopped(PathBuf);

impl Drop for Stopped {
    fn drop(&mut self) {
        let Ok(mut stream) = UnixStream::connect(self.0.join("local.sock")) else {
            return;
        };
        let Ok(frame) = serde_json::to_vec(&LocalRequest::Shutdown) else {
            return;
        };
        let length = u32::try_from(frame.len()).unwrap_or_default();
        stream.write_all(&length.to_be_bytes()).ok();
        stream.write_all(&frame).ok();
        stream.read_to_end(&mut Vec::new()).ok();
    }
}

fn serving(state: &Path, programs: &Path) -> Server {
    let mut child = Command::new(PROGRAM)
        .args(["--headless", "coordinator", "--node", "loopback"])
        .args(["--tailnet", "local", "--port", "0", "--name", "box"])
        .args(["--remote-listen", "127.0.0.1:0", "--state"])
        .arg(state)
        .arg("--confine-programs")
        .arg(programs)
        .stdout(Stdio::piped())
        .spawn()
        .expect("a home");
    let output = BufReader::new(child.stdout.take().expect("its output"));
    let server = Server(child);
    let listening = output
        .lines()
        .map_while(Result::ok)
        .any(|line| line.starts_with("listening "));
    assert!(listening, "the home did not start");
    server
}

fn request(state: &Path, key: &str) -> String {
    let output = Command::new(PROGRAM)
        .args(["--headless", "request-desktop", key, "--state"])
        .arg(state)
        .output()
        .expect("an answer");
    let said: serde_json::Value = serde_json::from_slice(&output.stdout).expect("a link");
    said["link"].as_str().expect("a link").to_owned()
}

fn window_home(desk: &Path, programs: &Path) -> Rc<Home> {
    let programs = programs.to_string_lossy().into_owned();
    let data: PathBuf = desk.to_owned();
    Home::supervised(
        desk,
        Box::new(move || {
            let program = Path::new(PROGRAM);
            if data.join("remote.json").exists() {
                return service::find_or_start_with(program, &data);
            }
            service::launch(
                program,
                &["--headless", "coordinator"],
                &data,
                &service::nodes(false, false),
                &["--confine-programs", &programs],
            )?;
            Ok(Found {
                directory: data.clone(),
                fallback: None,
                kind: service::ServiceKind::External,
            })
        }),
    )
    .expect("a desktop home")
}

#[gpui::test]
fn first_run_connects_this_computer_to_a_home_on_another(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let (there, desk) = (folder.path().join("home"), folder.path().join("desk"));
    let programs = folder.path().join("programs");
    let notes = folder.path().join("notes");
    fs::create_dir_all(&programs).expect("a program folder");
    fs::create_dir_all(&notes).expect("a project folder");
    let _server = serving(&there, &programs);

    let key = orbist_headless::desktop_key(&desk).expect("this computer's key");
    let link = {
        let host = Home::connect(&folder.path().join("host"), &there).expect("a home window");
        let (shell, cx) = open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&host))));
        press(cx, "enter");
        common::show_settings(&shell, cx, SettingsTab::Devices);
        let decide = |cx: &mut gpui::VisualTestContext, stroke: &str| {
            let link = request(&there, &key);
            host.settle();
            cx.update(|window, cx| shell.update(cx, |shell, cx| shell.tick(window, cx)));
            assert_seen(
                cx,
                &[
                    &format!("Desktop requesting Worker access · {key}"),
                    &format!("Allow {key}"),
                    &format!("Refuse {key}"),
                ],
            );
            press(cx, stroke);
            host.settle();
            assert_eq!(host.devices().requests, Vec::<DesktopRequest>::new());
            link
        };
        decide(cx, "alt-f");
        decide(cx, "alt-a")
    };
    let _stopped = Stopped(desk.clone());
    let home = window_home(&desk, &programs);
    let (shell, cx) = open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home))));
    press(cx, "right enter");
    assert_seen(
        cx,
        &["Connect to your other computer", "Connect", "Copy command"],
    );
    type_into(cx, "x");
    press(cx, "enter");
    assert_seen(cx, &["this is not a home link"]);
    press(cx, "backspace");
    type_into(cx, &link);
    press(cx, "enter");

    let deadline = Instant::now() + PATIENCE;
    while cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.tick(window, cx);
            shell.session().in_first_run()
        })
    }) {
        assert!(Instant::now() < deadline, "the home was never reached");
        thread::sleep(Duration::from_millis(50));
    }

    let file = notes.join("not-a-folder");
    std::fs::write(&file, "notes").expect("create file");
    let reason = home
        .add_project(&file.to_string_lossy(), "Invalid")
        .expect_err("host refusal");
    assert!(reason.contains("not a folder"), "{reason}");
    home.add_project(&notes.to_string_lossy(), "Keep notes")
        .expect("add project");
    home.settle();
    let seen = Home::connect(&folder.path().join("peek"), &there).expect("a view of the home");
    seen.settle();
    assert_eq!(seen.projects().len(), 1);
}
