#![allow(dead_code)]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::channel,
    thread,
    time::{Duration, Instant},
};

use orbist_protocol::{LocalReply, LocalRequest, LocalView};

const PATIENCE: Duration = Duration::from_secs(300);

pub struct Running(Child);

impl From<Child> for Running {
    fn from(child: Child) -> Self {
        Self(child)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

pub fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orbist-{name}-{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn agent(dir: &Path, body: &str) -> PathBuf {
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let program = bin.join("claude");
    let script = format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && echo 9.9 && exit 0\n[ \"$*\" = 'auth status --json' ] && echo '{{\"loggedIn\":true}}' && exit 0\n{body}"
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

pub fn coordinator(state: &Path, programs: &Path, extra: &[&str]) -> (Running, Vec<String>) {
    start_coordinator(
        &mut Command::new(env!("CARGO_BIN_EXE_orbist-headless")),
        state,
        programs,
        extra,
    )
}

pub fn start_coordinator(
    command: &mut Command,
    state: &Path,
    programs: &Path,
    extra: &[&str],
) -> (Running, Vec<String>) {
    let mut child = command
        .args(["coordinator", "--node", "loopback", "--name", "desk"])
        .args(["--tailnet", "acme", "--port", "0", "--state"])
        .arg(state)
        .arg("--confine-programs")
        .arg(programs)
        .args(extra)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    let running = Running(child);
    let (sender, lines) = channel();
    thread::spawn(move || {
        for line in output.lines().map_while(Result::ok) {
            sender.send(line).ok();
        }
    });
    let mut printed = Vec::new();
    loop {
        let line = lines.recv_timeout(PATIENCE).unwrap();
        if line.starts_with("listening ") {
            return (running, printed);
        }
        printed.push(line);
    }
}

pub fn worker(state: &Path, programs: &Path, name: &str, token: &str) -> Running {
    let child = Command::new(env!("CARGO_BIN_EXE_orbist-headless"))
        .args(["worker", "--node", "loopback", "--name", name])
        .args(["--tailnet", "acme", "--join", token, "--state"])
        .arg(state)
        .arg("--confine-programs")
        .arg(programs)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    Running(child)
}

pub struct Client(UnixStream);

impl Client {
    pub fn connect(state: &Path) -> Self {
        let stream = UnixStream::connect(state.join("local.sock")).unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        Self(stream)
    }

    pub fn closed(&mut self) -> bool {
        matches!(self.0.read(&mut [0; 1]), Ok(0))
    }

    pub fn send(&mut self, request: &LocalRequest) {
        self.send_raw(&serde_json::to_vec(request).unwrap());
    }

    pub fn send_raw(&mut self, frame: &[u8]) {
        let length = u32::try_from(frame.len()).unwrap();
        self.0.write_all(&length.to_be_bytes()).unwrap();
        self.0.write_all(frame).unwrap();
    }

    pub fn receive(&mut self) -> LocalReply {
        let mut length = [0; 4];
        self.0.read_exact(&mut length).unwrap();
        let mut frame = vec![0; usize::try_from(u32::from_be_bytes(length)).unwrap()];
        self.0.read_exact(&mut frame).unwrap();
        serde_json::from_slice(&frame).unwrap()
    }

    pub fn call(&mut self, request: &LocalRequest) -> LocalReply {
        self.send(request);
        self.receive()
    }

    pub fn view(&mut self) -> LocalView {
        match self.receive() {
            LocalReply::View(view) => *view,
            other => panic!("expected a view, got {other:?}"),
        }
    }

    pub fn view_after(&mut self, request: &LocalRequest) -> LocalView {
        self.send(request);
        self.view()
    }

    pub fn until(&mut self, met: impl Fn(&LocalView) -> bool) -> LocalView {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let view = self.view_after(&LocalRequest::View);
            if met(&view) {
                return view;
            }
            assert!(Instant::now() < deadline, "{view:?}");
            thread::sleep(Duration::from_millis(50));
        }
    }
}
