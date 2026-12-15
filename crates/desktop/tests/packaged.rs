#![allow(clippy::expect_used)]
#![cfg(target_os = "linux")]

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use orbist_desktop::live::Home;
use orbist_engine::execution::Programs;
use orbist_protocol::LocalRequest;

const SOCKET: &str = "wayland-orbist";

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

struct Service<'a>(&'a Path);

impl Drop for Service<'_> {
    fn drop(&mut self) {
        let frame = serde_json::to_vec(&LocalRequest::Shutdown).expect("a request");
        let length = u32::try_from(frame.len()).expect("a short frame");
        if let Ok(mut stream) = UnixStream::connect(self.0.join("local.sock")) {
            stream.write_all(&length.to_be_bytes()).ok();
            stream.write_all(&frame).ok();
        }
    }
}

fn compositor() -> Command {
    if std::env::var_os("ORBIST_XVFB").is_some() {
        let mut command = Command::new("weston");
        command.args([
            "--backend=x11",
            "--use-pixman",
            &format!("--socket={SOCKET}"),
        ]);
        return command;
    }
    let kwin = Command::new("kwin_wayland")
        .arg("--version")
        .output()
        .is_ok_and(|ran| ran.status.success());
    let mut command = if kwin {
        let mut command = Command::new("kwin_wayland");
        command.args(["--virtual", "--no-lockscreen", "--socket", SOCKET]);
        command
    } else {
        let mut command = Command::new("weston");
        command.args(["--backend=headless", &format!("--socket={SOCKET}")]);
        command
    };
    command
        .env_remove("DISPLAY")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while !ready() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore = "needs ORBIST_PACKAGED, a release binary, and kwin_wayland or weston"]
fn the_release_binary_starts_its_service_and_draws_its_window() {
    let binary = std::env::var_os("ORBIST_PACKAGED").expect("ORBIST_PACKAGED names the binary");
    assert!(
        !Path::new("/var/run/tailscale/tailscaled.sock").exists(),
        "the app would join this computer's tailnet; hide the socket with bwrap --tmpfs /run/tailscale"
    );
    let folder = tempfile::tempdir().expect("a temporary folder");
    let at = |name: &str| folder.path().join(name);
    for name in ["run", "home", "data", "state", "bin"] {
        fs::create_dir(at(name)).expect("a folder");
    }
    fs::set_permissions(at("run"), fs::Permissions::from_mode(0o700)).expect("a private folder");

    let _screen = Running(
        compositor()
            .env("XDG_RUNTIME_DIR", at("run"))
            .env_remove("WAYLAND_DISPLAY")
            .spawn()
            .expect("a headless compositor"),
    );
    until("the compositor did not listen", || {
        at("run").join(SOCKET).exists()
    });

    let programs = Programs::confined(at("bin"), folder.path());
    let data = at("data");
    let _service = Service(&data);
    let log = fs::File::create(at("app.log")).expect("a log");
    let mut app = Running(
        Command::new(binary)
            .env("PATH", programs.search_path())
            .env_remove("TS_AUTH_KEY")
            .env("XDG_RUNTIME_DIR", at("run"))
            .env("WAYLAND_DISPLAY", SOCKET)
            .env("WAYLAND_DEBUG", "1")
            .env("HOME", at("home"))
            .env("XDG_STATE_HOME", at("state"))
            .env("ORBIST_DATA_DIR", &data)
            .env_remove("DISPLAY")
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .expect("the release binary runs"),
    );
    let logged = || fs::read_to_string(at("app.log")).unwrap_or_default();
    until("no frame was presented", || {
        logged().contains(".attach(wl_buffer")
    });
    until("the service did not answer", || {
        data.join("local.sock").exists()
    });
    let observer = Home::connect(&at("home"), &data).expect("the service the app started");
    observer.settle();

    assert!(logged().contains("set_app_id(\"orbist\")"));
    assert!(app.0.try_wait().expect("a child").is_none(), "{}", logged());
}
