#![allow(clippy::unwrap_used, clippy::panic)]

use std::{
    cell::RefCell,
    collections::BTreeSet,
    fs,
    io::{BufRead, BufReader},
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

#[path = "support/ports.rs"]
mod ports;

use ports::{EPHEMERAL_START, free_address};

const PATIENCE: Duration = Duration::from_secs(300);

struct Running {
    child: Child,
    lines: Receiver<String>,
    skipped: RefCell<Vec<String>>,
}

impl Running {
    fn line_starting(&self, prefix: &str) -> String {
        let mut skipped = self.skipped.borrow_mut();
        if let Some(at) = skipped.iter().position(|line| line.starts_with(prefix)) {
            return skipped.remove(at)[prefix.len()..].to_owned();
        }
        let deadline = Instant::now() + PATIENCE;
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("no line starting {prefix:?} before deadline"));
            let line = self
                .lines
                .recv_timeout(remaining)
                .unwrap_or_else(|error| panic!("no line starting {prefix:?}: {error}"));
            if let Some(rest) = line.strip_prefix(prefix) {
                return rest.to_owned();
            }
            skipped.push(line);
        }
    }
}

fn generation(running: &Running, state: &str) -> u64 {
    running
        .line_starting(&format!("{state} generation "))
        .parse()
        .unwrap()
}

impl Drop for Running {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

fn headless() -> Command {
    Command::new(env!("CARGO_BIN_EXE_orbist-headless"))
}

fn coordinator(state: &Path, offers: &[&str]) -> Running {
    let programs = state.with_extension("programs");
    fs::create_dir_all(&programs).unwrap();
    let mut command = headless();
    command
        .args(["coordinator", "--node", "loopback", "--name", "desk"])
        .args(["--tailnet", "acme", "--port", "0", "--state"])
        .arg(state)
        .arg("--confine-programs")
        .arg(programs);
    for offer in offers {
        command.args(["--offer", offer]);
    }
    start(command)
}

fn start(mut command: Command) -> Running {
    let mut child = command.stdout(Stdio::piped()).spawn().unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    let (sender, lines) = channel();
    std::thread::spawn(move || {
        for line in output.lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    Running {
        child,
        lines,
        skipped: RefCell::default(),
    }
}

fn join(state: &Path, name: &str, token: &str) -> Output {
    headless()
        .args(["worker", "--node", "loopback", "--name", name])
        .args(["--tailnet", "acme", "--once", "--join", token, "--state"])
        .arg(state)
        .output()
        .unwrap()
}

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orbist-headless-{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_worker_process_enrolls_with_a_coordinator_process() {
    let dir = scratch();
    let home = coordinator(&dir.join("home"), &["box=worker"]);
    let token = home.line_starting("offer box ");

    let joined = join(&dir.join("box"), "box", &token);
    assert!(joined.status.success(), "{joined:?}");
    assert!(String::from_utf8_lossy(&joined.stdout).contains("enrolled"));
    assert_eq!(home.line_starting("session box: "), "ok");

    let second = headless()
        .args(["coordinator", "--node", "loopback", "--name", "desk"])
        .args(["--tailnet", "acme", "--port", "0", "--state"])
        .arg(dir.join("home"))
        .output()
        .unwrap();
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("another process"));

    let stolen = join(&dir.join("thief"), "thief", &token);
    assert!(!stolen.status.success());
    assert!(String::from_utf8_lossy(&stolen.stderr).contains("already used"));
    fs::remove_dir_all(&dir).ok();
}

fn member(command: &str, state: &Path, name: &str, port: &str, flags: &[String]) -> Running {
    let programs = state.with_extension("programs");
    fs::create_dir_all(&programs).unwrap();
    let mut process = headless();
    process
        .args([command, "--node", "loopback", "--name", name])
        .args(["--tailnet", "acme", "--port", port, "--state"])
        .arg(state)
        .arg("--confine-programs")
        .arg(programs)
        .args(flags);
    start(process)
}

#[test]
fn a_standby_process_takes_over_when_the_coordinator_dies() {
    let dir = std::env::temp_dir().join(format!("orbist-replicas-{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    let [desk, spare, judge] = [free_address(), free_address(), free_address()];
    let port = |address: &str| address.rsplit(':').next().unwrap().to_owned();
    let flags = |home: String, peer: String| ["--home".to_owned(), home, "--peer".to_owned(), peer];
    let standby = member(
        "standby",
        &dir.join("spare"),
        "spare",
        &port(&spare),
        &flags(format!("desk={desk}"), format!("judge={judge}")),
    );
    standby.line_starting("listening ");
    let witness = member(
        "witness",
        &dir.join("judge"),
        "judge",
        &port(&judge),
        &flags(format!("desk={desk}"), format!("spare={spare}")),
    );
    witness.line_starting("listening ");
    let home = member(
        "coordinator",
        &dir.join("desk"),
        "desk",
        &port(&desk),
        &[
            "--standby".to_owned(),
            format!("spare={spare}"),
            "--witness".to_owned(),
            format!("judge={judge}"),
            "--offer".to_owned(),
            "box=worker".to_owned(),
        ],
    );
    home.line_starting("replicated");
    home.line_starting("listening ");
    drop(home);
    assert!(generation(&standby, "leading") > 1);
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_worker_keeps_its_session_on_the_standby_that_takes_over() {
    let dir = std::env::temp_dir().join(format!("orbist-takeover-{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    let [desk, spare, third] = [free_address(), free_address(), free_address()];
    let port = |address: &str| address.rsplit(':').next().unwrap().to_owned();
    let followers = [
        ("spare", &spare, format!("third={third}")),
        ("third", &third, format!("spare={spare}")),
    ]
    .map(|(name, address, peer)| {
        let flags = [
            "--home".to_owned(),
            format!("desk={desk}"),
            "--peer".to_owned(),
            peer,
        ];
        let follower = member("standby", &dir.join(name), name, &port(address), &flags);
        follower.line_starting("listening ");
        follower
    });
    let flags = [
        "--standby".to_owned(),
        format!("spare={spare}"),
        "--standby".to_owned(),
        format!("third={third}"),
        "--offer".to_owned(),
        "box=worker".to_owned(),
    ];
    let home = member(
        "coordinator",
        &dir.join("desk"),
        "desk",
        &port(&desk),
        &flags,
    );
    home.line_starting("replicated");
    let token = home.line_starting("offer box ");
    home.line_starting("listening ");
    let mut worker = headless();
    worker
        .args(["worker", "--node", "loopback", "--name", "box"])
        .args(["--tailnet", "acme", "--join", &token, "--state"])
        .arg(dir.join("box"));
    let worker = start(worker);
    worker.line_starting("enrolled");

    drop(home);
    let [spare, third] = followers;
    assert!(generation(&spare, "leading") > 1);
    assert_eq!(spare.line_starting("session box: "), "ok");
    drop((worker, third));
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_restarted_old_coordinator_rejoins_as_a_follower() {
    let dir = std::env::temp_dir().join(format!("orbist-rejoin-{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    let [desk, spare, judge] = [free_address(), free_address(), free_address()];
    let port = |address: &str| address.rsplit(':').next().unwrap().to_owned();
    let flags = |home: String, peer: String| ["--home".to_owned(), home, "--peer".to_owned(), peer];
    let standby = member(
        "standby",
        &dir.join("spare"),
        "spare",
        &port(&spare),
        &flags(format!("desk={desk}"), format!("judge={judge}")),
    );
    let witness = member(
        "witness",
        &dir.join("judge"),
        "judge",
        &port(&judge),
        &flags(format!("desk={desk}"), format!("spare={spare}")),
    );
    standby.line_starting("listening ");
    witness.line_starting("listening ");
    let coordinator_flags = [
        "--standby".to_owned(),
        format!("spare={spare}"),
        "--witness".to_owned(),
        format!("judge={judge}"),
    ];
    let start_desk = || {
        member(
            "coordinator",
            &dir.join("desk"),
            "desk",
            &port(&desk),
            &coordinator_flags,
        )
    };
    let home = start_desk();
    home.line_starting("replicated");
    drop(home);
    let taken = generation(&standby, "leading");
    assert!(taken > 1);
    let returned = start_desk();
    let followed = generation(&returned, "following");
    assert!(followed >= taken, "{followed} < {taken}");
    drop(standby);
    assert!(generation(&returned, "leading") > followed);
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_reserved_port_is_never_handed_out_again_while_members_start() {
    let mut seen = BTreeSet::new();
    std::thread::scope(|scope| {
        let running = Arc::new(());
        for _ in 0..16 {
            let active = Arc::downgrade(&running);
            scope.spawn(move || {
                while active.strong_count() != 0 {
                    headless().arg("--version").output().unwrap();
                }
            });
        }
        let outcomes: Vec<_> = (0..1500)
            .map(|_| {
                let address: SocketAddr = free_address().parse().unwrap();
                (address, TcpListener::bind(address).map(drop))
            })
            .collect();
        drop(running);
        for (address, bound) in outcomes {
            assert!(address.port() < EPHEMERAL_START, "{address}");
            assert!(seen.insert(address.port()), "{address}");
            assert!(bound.is_ok(), "{address}: {bound:?}");
        }
    });
}

fn keyed_home(dir: &Path) -> anyhow::Result<(Running, String)> {
    let worker = orbist_headless::desktop_key(&dir.join("box"))?;
    let mut command = headless();
    command
        .args(["coordinator", "--node", "lan", "--name", "desk"])
        .args(["--bind", "127.0.0.1", "--port", "0", "--state"])
        .arg(dir.join("home"))
        .arg("--confine-programs")
        .arg(dir)
        .arg("--pin")
        .arg(format!("box={worker}"))
        .args(["--offer", "box=worker"]);
    let home = start(command);
    let token = home.line_starting("offer box ");
    Ok((home, token))
}

fn keyed_worker(dir: &Path, node: &str, token: &str) -> Command {
    let mut command = headless();
    command
        .args([
            "worker", "--node", node, "--name", "box", "--once", "--join", token,
        ])
        .arg("--state")
        .arg(dir)
        .arg("--confine-programs")
        .arg(dir);
    command
}

#[test]
fn lan_enrollment_pins_both_keys_before_spending_the_offer() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (_home, token) = keyed_home(dir.path())?;
    let mut offer: orbist_protocol::PairingOffer = token.parse()?;
    assert_eq!(
        offer.home.identity.node_key.0,
        orbist_headless::desktop_key(&dir.path().join("home"))?
    );
    let impostor = dir.path().join("impostor");
    let worker = dir.path().join("box");
    offer.home.identity.node_key.0 = orbist_headless::desktop_key(&impostor)?;
    assert!(
        !keyed_worker(&worker, "lan", &offer.to_token()?)
            .output()?
            .status
            .success()
    );
    assert!(
        !keyed_worker(&impostor, "lan", &token)
            .output()?
            .status
            .success()
    );
    let joined = keyed_worker(&worker, "lan", &token).output()?;
    assert!(joined.status.success(), "{joined:?}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn ssh_enrollment_checks_the_host_key_before_pairing() -> anyhow::Result<()> {
    let sshd = Path::new("/usr/sbin/sshd");
    let Ok(user) = std::env::var("USER") else {
        return Ok(());
    };
    if !sshd.exists() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    for name in ["host", "client"] {
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(root.join(name))
            .status()?;
        assert!(status.success());
    }
    let address = free_address();
    let port = address.parse::<SocketAddr>()?.port();
    let config = root.join("sshd_config");
    let directory = root.display();
    fs::write(
        &config,
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {directory}/host\n\
             AuthorizedKeysFile {directory}/client.pub\nStrictModes no\nUsePAM no\n\
             PasswordAuthentication no\nPidFile {directory}/sshd.pid\n"
        ),
    )?;
    let mut command = Command::new(sshd);
    command.args(["-D", "-e", "-f"]).arg(config);
    let mut server = start(command);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(&address).is_err() {
        assert!(server.child.try_wait()?.is_none() && std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    let (_home, token) = keyed_home(root)?;
    for name in ["client", "host"] {
        let key = russh::keys::load_secret_key(root.join(name), None)?;
        let pin = key.public_key().fingerprint(russh::keys::HashAlg::Sha256);
        let joined = keyed_worker(&root.join("box"), "ssh", &token)
            .args(["--ssh", &address, "--ssh-user", &user, "--ssh-key"])
            .arg(root.join("client"))
            .arg("--ssh-host-key")
            .arg(pin.to_string())
            .output()?;
        assert_eq!(joined.status.success(), name == "host", "{joined:?}");
    }
    Ok(())
}

#[test]
fn keyed_offers_require_a_unique_member_fingerprint() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let pin = orbist_headless::desktop_key(&dir.path().join("box"))?;
    let worker = format!("box={pin}");
    let alias = format!("other={pin}");
    for (args, reason) in [
        (vec![], "missing --pin for box"),
        (vec!["--pin", "box=bad"], "invalid or repeated fingerprint"),
        (
            vec!["--pin", &worker, "--pin", &alias],
            "invalid or repeated fingerprint",
        ),
    ] {
        let output = headless()
            .args(["coordinator", "--node", "lan", "--name", "desk"])
            .args(["--offer", "box=worker", "--port", "0", "--state"])
            .arg(dir.path().join("home"))
            .args(args)
            .output()?;
        assert!(!output.status.success());
        assert!(String::from_utf8(output.stderr)?.contains(reason));
    }
    Ok(())
}
