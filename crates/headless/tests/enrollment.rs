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
        .arg("--confine-programs")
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
    process.stderr(Stdio::piped());
    let mut running = start(process);
    let errors = BufReader::new(running.child.stderr.take().unwrap());
    let pid = running.child.id();
    let name = name.to_owned();
    std::thread::spawn(move || {
        for line in errors.lines().map_while(Result::ok) {
            eprintln!("[{name} {pid}] {line}");
        }
    });
    running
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

fn three_voters(dir: &Path) -> (impl Fn() -> Running + '_, [Running; 2]) {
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
    let start_home = move || {
        member(
            "coordinator",
            &dir.join("desk"),
            "desk",
            &port(&desk),
            &flags,
        )
    };
    (start_home, followers)
}

#[test]
fn a_worker_keeps_its_session_on_the_standby_that_takes_over() {
    let dir = std::env::temp_dir().join(format!("orbist-takeover-{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    let (start_home, followers) = three_voters(&dir);
    let home = start_home();
    home.line_starting("replicated");
    let token = home.line_starting("offer box ");
    home.line_starting("listening ");
    let mut worker = headless();
    worker
        .args(["worker", "--node", "loopback", "--name", "box"])
        .args(["--tailnet", "acme", "--join", &token, "--state"])
        .arg(dir.join("box"))
        .arg("--confine-programs")
        .arg(dir.join("third.programs"));
    let worker = start(worker);
    worker.line_starting("enrolled");

    drop(home);
    let [spare, third] = followers;
    assert!(generation(&spare, "leading") > 1);
    for _ in 0..2 {
        assert_eq!(spare.line_starting("session box: "), "ok");
    }
    drop((worker, third));
    fs::remove_dir_all(&dir).ok();
}

#[cfg(unix)]
mod support;

#[cfg(unix)]
fn leave_orphan(path: &Path) {
    use orbist_fleet::{Link, Replica, ReplicaError, Topology};
    use orbist_store::{Change, Scope, Store};

    let topology = Topology {
        data_voters: vec!["desk".into()],
        witness: None,
    };
    let mut offline = Replica::open("desk", Store::open(path).unwrap(), topology).unwrap();
    let orphan = Change::Delete {
        scope: Scope::Requests,
        key: "orphaned-write".into(),
    };
    assert!(matches!(
        offline.submit(&[orphan], &mut [] as &mut [Link]),
        Err(ReplicaError::Unreplicated)
    ));
}

#[cfg(unix)]
fn counting_agent(state: &Path) -> PathBuf {
    let bin = support::agent(
        state,
        r#"
read line
echo started >> "$0.starts"
echo '{"type":"result","is_error":false,"session_id":"s1","result":"complete","usage":{"input_tokens":3,"output_tokens":4}}'
"#,
    );
    fs::rename(bin, state.with_extension("programs")).unwrap();
    state.with_extension("programs").join("claude.starts")
}

#[cfg(unix)]
#[test]
fn rejoining_home_refuses_writes_and_recovers_only_the_successors_runs() {
    use orbist_domain::projects::NavigationTarget;
    use orbist_protocol::{Capture, Command as Intent, LocalReply, LocalRequest, RequestId};
    use orbist_store::{Scope, Store};
    use support::Client;

    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    let old = dir.join("desk");
    let next = dir.join("spare");
    let old_starts = counting_agent(&old);
    let next_starts = counting_agent(&next);
    let (start_home, [standby, voter]) = three_voters(dir);
    let home = start_home();
    let token = home.line_starting("offer box ");
    home.line_starting("replicated");
    drop(home);
    let path = old.join("orbist.redb");
    leave_orphan(&path);

    let term = generation(&standby, "leading");
    assert!(term > 1);
    standby.line_starting("listening ");
    let ask = |id: &str| {
        LocalRequest::Submit(Intent::Ask {
            request: RequestId(id.into()),
            target: NavigationTarget::Global,
            capture: Capture::Typed(id.into()),
        })
    };
    let mut leader = Client::connect(&next);
    let run = |client: &mut Client, id| {
        let LocalReply::Accepted { task } = client.call(&ask(id)) else {
            panic!("ask refused")
        };
        let deadline = Instant::now() + PATIENCE;
        loop {
            let view = client.view_after(&LocalRequest::View);
            if view.runs.iter().any(|r| r.task == task && r.ended > 0) {
                break task;
            }
            assert!(Instant::now() < deadline, "{view:?}");
        }
    };
    let first = run(&mut leader, "before-return");
    let returned = start_home();
    assert_eq!(generation(&returned, "following"), term);
    returned.line_starting("listening ");
    let mut follower = Client::connect(&old);
    let refused = follower.call(&ask("do-not-run"));
    assert!(
        matches!(&refused, LocalReply::Refused { reason } if reason.contains("spare")),
        "{refused:?}"
    );
    let denied = join(&dir.join("box"), "box", &token);
    assert!(!denied.status.success());
    assert!(
        String::from_utf8_lossy(&denied.stderr).contains("spare"),
        "{denied:?}"
    );
    let second = run(&mut leader, "after-return");
    assert_eq!(fs::read_to_string(next_starts).unwrap().lines().count(), 2);
    assert!(!old_starts.exists());
    drop(standby);
    assert!(generation(&returned, "leading") > term);
    returned.line_starting("listening ");
    let mut promoted = Client::connect(&old);
    let view = promoted.view_after(&LocalRequest::View);
    assert_eq!(view.runs.len(), 2);
    for task in [first, second] {
        assert!(view.runs.iter().any(|r| r.task == task && r.ended > 0));
    }
    run(&mut promoted, "promoted");
    assert_eq!(fs::read_to_string(old_starts).unwrap(), "started\n");
    drop((returned, voter));
    let log = |path: &Path| Store::open(path).unwrap().records(Scope::Log).unwrap();
    let recovered = log(&path);
    assert!(recovered.starts_with(&log(&next.join("orbist.redb"))));
    assert!(
        recovered
            .iter()
            .all(|r| !r.value.to_string().contains("orphaned-write"))
    );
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

#[cfg(unix)]
fn signal(running: &Running, signal: rustix::process::Signal) {
    let pid = rustix::process::Pid::from_raw(i32::try_from(running.child.id()).unwrap()).unwrap();
    rustix::process::kill_process(pid, signal).unwrap();
}

#[cfg(unix)]
fn silent(running: &Running, prefix: &str, since: u64, window: Duration) {
    let current = |line: &str| {
        line.strip_prefix(prefix)
            .and_then(|generation| generation.parse::<u64>().ok())
            .is_some_and(|generation| generation >= since)
    };
    if let Some(line) = running.skipped.borrow().iter().find(|line| current(line)) {
        panic!("unexpected {line:?}");
    }
    let deadline = Instant::now() + window;
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        match running.lines.recv_timeout(remaining) {
            Ok(line) => assert!(!current(&line), "unexpected {line:?}"),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return,
            Err(error) => panic!("the process stopped: {error}"),
        }
    }
}

#[cfg(unix)]
#[test]
fn a_suspended_home_wakes_as_a_follower_and_never_takes_authority_back() {
    use orbist_protocol::{LocalReply, LocalRequest};
    use rustix::process::Signal;
    use support::Client;

    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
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
        ],
    );
    home.line_starting("replicated");
    home.line_starting("listening ");
    eprintln!("desk View before suspension");
    Client::connect(&dir.join("desk")).view_after(&LocalRequest::View);

    signal(&home, Signal::STOP);
    let taken = generation(&standby, "leading");
    assert!(taken > 1);
    standby.line_starting("listening ");
    eprintln!("spare Status during suspension");
    assert!(matches!(
        Client::connect(&dir.join("spare")).call(&LocalRequest::Status),
        LocalReply::Status(_)
    ));
    signal(&home, Signal::CONT);

    let followed = generation(&home, "following");
    assert!(followed >= taken, "{followed} < {taken}");
    home.line_starting("listening ");
    let refused_on_return = |client: &mut Client| {
        eprintln!("desk View after resume");
        let reply = client.call(&LocalRequest::View);
        assert!(
            matches!(&reply, LocalReply::Refused { reason } if reason.contains("spare")),
            "{reply:?}"
        );
    };
    let mut returned = Client::connect(&dir.join("desk"));
    refused_on_return(&mut returned);
    silent(&home, "leading generation ", taken, Duration::from_secs(25));
    silent(
        &standby,
        "following generation ",
        taken,
        Duration::from_secs(1),
    );
    refused_on_return(&mut Client::connect(&dir.join("desk")));
    let mut leader = Client::connect(&dir.join("spare"));
    eprintln!("spare View after resume");
    leader.view_after(&LocalRequest::View);
    eprintln!("desk Shutdown");
    assert_eq!(
        Client::connect(&dir.join("desk")).call(&LocalRequest::Shutdown),
        LocalReply::Done
    );
    drop((home, standby, witness));
}

#[cfg(not(unix))]
#[test]
#[ignore = "pausing a process needs SIGSTOP and SIGCONT, which Windows lacks; the restart rejoin test covers the returning home"]
fn a_suspended_home_wakes_as_a_follower_and_never_takes_authority_back() {}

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
    home.line_starting("listening ");
    Ok((home, token))
}

fn keyed_worker(dir: &Path, node: &str, token: &str) -> Command {
    let mut command = tokenless_worker(dir, node);
    command.args(["--join", token]);
    command
}

fn tokenless_worker(dir: &Path, node: &str) -> Command {
    let mut command = headless();
    command
        .args(["worker", "--node", node, "--name", "box", "--once"])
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

#[test]
fn a_worker_the_coordinator_has_not_pinned_is_told_how_to_get_pinned() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (_home, token) = keyed_home(dir.path())?;
    let stranger = dir.path().join("stranger");
    let refused = keyed_worker(&stranger, "lan", &token).output()?;
    assert!(!refused.status.success());
    let said = String::from_utf8_lossy(&refused.stderr).into_owned()
        + &String::from_utf8_lossy(&refused.stdout);
    assert!(!said.contains("connection closed"), "{said}");
    assert!(said.contains("not pinned or trusted"), "{said}");
    assert!(said.contains("--pin"), "{said}");
    assert!(said.contains("remote-key"), "{said}");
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
        (
            vec![],
            "missing --pin for box: on box run `orbist --headless remote-key --state DIR`",
        ),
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

fn piped(mut command: Command, input: &str) -> anyhow::Result<Output> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(input.as_bytes())?;
    Ok(child.wait_with_output()?)
}

fn warnings(output: &Output) -> usize {
    String::from_utf8_lossy(&output.stderr)
        .matches("--join TOKEN is visible")
        .count()
}

#[test]
fn a_lan_coordinator_prints_a_tokenless_join_command_for_a_private_token_file() -> anyhow::Result<()>
{
    let dir = tempfile::tempdir()?;
    let (home, token) = keyed_home(dir.path())?;
    let line = home.line_starting("join box: ");
    for needle in ["worker", "--node lan", "--name box", "--join -"] {
        assert!(line.contains(needle), "{line}");
    }
    assert!(!line.contains(&token), "{line}");
    assert!(!line.contains("--bind"), "{line}");
    let worker = dir.path().join("box");

    let file = dir.path().join("token");
    std::fs::write(&file, format!("{token}\n"))?;
    #[cfg(unix)]
    std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    let joined = tokenless_worker(&worker, "lan")
        .arg("--join-file")
        .arg(&file)
        .output()?;
    assert!(joined.status.success(), "{joined:?}");
    assert_eq!(warnings(&joined), 0, "{joined:?}");
    Ok(())
}

#[test]
fn a_lan_worker_reads_a_piped_token_from_stdin() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (_home, token) = keyed_home(dir.path())?;
    let mut command = tokenless_worker(&dir.path().join("box"), "lan");
    command.args(["--join", "-"]);
    let joined = piped(command, &format!("{token}\n"))?;
    assert!(joined.status.success(), "{joined:?}");
    assert_eq!(warnings(&joined), 0, "{joined:?}");
    Ok(())
}

#[test]
fn a_token_on_the_command_line_still_joins_with_one_warning() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (_home, token) = keyed_home(dir.path())?;
    let joined = keyed_worker(&dir.path().join("box"), "lan", &token).output()?;
    assert!(joined.status.success(), "{joined:?}");
    assert_eq!(warnings(&joined), 1, "{joined:?}");
    Ok(())
}

#[test]
fn a_worker_without_a_token_source_or_with_two_is_refused() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let none = tokenless_worker(dir.path(), "lan").output()?;
    assert!(!none.status.success());
    let stderr = String::from_utf8(none.stderr)?;
    assert!(
        stderr.contains("no pairing token: pass --join-file PATH or --join - (read from stdin)"),
        "{stderr}"
    );
    let both = tokenless_worker(dir.path(), "lan")
        .args(["--join", "x", "--join-file", "y"])
        .output()?;
    assert!(!both.status.success());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_token_file_readable_by_others_is_refused() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let (_home, token) = keyed_home(dir.path())?;
    let file = dir.path().join("token");
    std::fs::write(&file, &token)?;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644))?;
    let refused = tokenless_worker(&dir.path().join("box"), "lan")
        .arg("--join-file")
        .arg(&file)
        .output()?;
    assert!(!refused.status.success());
    let stderr = String::from_utf8(refused.stderr)?;
    assert!(
        stderr.contains(&format!(
            "refusing --join-file {0}: it is accessible by group or others; run chmod 600 {0}",
            file.display()
        )),
        "{stderr}"
    );
    assert!(!stderr.contains(&token));
    Ok(())
}

#[test]
fn a_missing_token_file_is_named_in_the_error() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("absent");
    let output = tokenless_worker(dir.path(), "lan")
        .arg("--join-file")
        .arg(&file)
        .output()?;
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr)?;
    assert!(
        stderr.contains(&format!("cannot read --join-file {}", file.display())),
        "{stderr}"
    );
    Ok(())
}

#[cfg(unix)]
fn refused_file(
    setup: impl FnOnce(&Path) -> anyhow::Result<std::path::PathBuf>,
) -> anyhow::Result<(String, String)> {
    let dir = tempfile::tempdir()?;
    let (_home, token) = keyed_home(dir.path())?;
    let file = setup(dir.path())?;
    let output = tokenless_worker(&dir.path().join("box"), "lan")
        .arg("--join-file")
        .arg(&file)
        .stdin(std::process::Stdio::null())
        .output()?;
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr)?;
    assert!(!stderr.contains(&token));
    Ok((stderr, file.display().to_string()))
}

#[cfg(unix)]
fn private_file(path: &Path, contents: &[u8], mode: u32) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, contents)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[test]
fn a_worker_with_no_or_empty_stdin_is_refused() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    for input in ["", "\n"] {
        let mut command = tokenless_worker(dir.path(), "lan");
        command.args(["--join", "-"]);
        let output = piped(command, input)?;
        assert!(!output.status.success());
        let stderr = String::from_utf8(output.stderr)?;
        assert!(stderr.contains("no pairing token on stdin"), "{stderr}");
    }
    Ok(())
}

#[test]
fn an_oversized_stdin_token_is_refused() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut command = tokenless_worker(dir.path(), "lan");
    command.args(["--join", "-"]);
    let output = piped(command, &"a".repeat(5000))?;
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr)?;
    assert!(
        stderr.contains("refusing the stdin token: longer than 4096 bytes"),
        "{stderr}"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn an_empty_token_file_is_refused() -> anyhow::Result<()> {
    let (stderr, file) = refused_file(|dir| {
        let file = dir.join("token");
        private_file(&file, b" \n", 0o600)?;
        Ok(file)
    })?;
    assert!(
        stderr.contains(&format!("--join-file {file} contains no pairing token")),
        "{stderr}"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_symlink_to_a_private_token_file_joins_and_to_a_shared_one_is_refused() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (_home, token) = keyed_home(dir.path())?;
    let real = dir.path().join("real");
    private_file(&real, token.as_bytes(), 0o600)?;
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link)?;
    let joined = tokenless_worker(&dir.path().join("box"), "lan")
        .arg("--join-file")
        .arg(&link)
        .output()?;
    assert!(joined.status.success(), "{joined:?}");
    let (stderr, _) = refused_file(|dir| {
        let real = dir.join("shared");
        private_file(&real, b"x", 0o644)?;
        let link = dir.join("shared-link");
        std::os::unix::fs::symlink(&real, &link)?;
        Ok(link)
    })?;
    assert!(stderr.contains("accessible by group or others"), "{stderr}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_group_writable_token_file_is_refused() -> anyhow::Result<()> {
    let (stderr, file) = refused_file(|dir| {
        let file = dir.join("token");
        private_file(&file, b"x", 0o620)?;
        Ok(file)
    })?;
    assert!(
        stderr.contains(&format!(
            "refusing --join-file {file}: it is accessible by group or others; run chmod 600 {file}"
        )),
        "{stderr}"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_fifo_token_file_is_refused_without_blocking() -> anyhow::Result<()> {
    let (stderr, file) = refused_file(|dir| {
        let fifo = dir.join("fifo");
        let status = Command::new("mkfifo")
            .arg("-m")
            .arg("600")
            .arg(&fifo)
            .status()?;
        assert!(status.success());
        Ok(fifo)
    })?;
    assert!(
        stderr.contains(&format!("refusing --join-file {file}: not a regular file")),
        "{stderr}"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_device_token_file_is_refused() -> anyhow::Result<()> {
    let (stderr, _) = refused_file(|_| Ok("/dev/zero".into()))?;
    assert!(
        stderr.contains("refusing --join-file /dev/zero: not a regular file"),
        "{stderr}"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn an_oversized_token_file_is_refused() -> anyhow::Result<()> {
    let (stderr, file) = refused_file(|dir| {
        let file = dir.join("token");
        private_file(&file, &[b'a'; 5000], 0o600)?;
        Ok(file)
    })?;
    assert!(
        stderr.contains(&format!(
            "refusing --join-file {file}: larger than 4096 bytes"
        )),
        "{stderr}"
    );
    Ok(())
}

#[test]
fn installer_checks_the_home_tls_pin_before_saving_or_applying() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let state = dir.path().join("home");
    let pin = orbist_headless::desktop_key(&state)?;
    let mut command = headless();
    command
        .args(["coordinator", "--node", "lan", "--name", "desk"])
        .args(["--bind", "127.0.0.1", "--port", "0", "--state"])
        .arg(state)
        .arg("--confine-programs")
        .arg(dir.path())
        .args(["--enroll-listen", "127.0.0.1:0"]);
    let home = start(command);
    let status = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args(["-B", "scripts/install_test.py", "PinnedEnrollment"])
        .env("ORBIST_TEST_BINARY", env!("CARGO_BIN_EXE_orbist-headless"))
        .env("ORBIST_TEST_ADDRESS", home.line_starting("enroll "))
        .env("ORBIST_TEST_PIN", pin)
        .status()?;
    assert!(status.success(), "installer TLS check failed with {status}");
    Ok(())
}

#[test]
fn live_lan_codes_pair_two_workers_once_without_offer_secrets_in_argv() -> anyhow::Result<()> {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    let dir = tempfile::tempdir()?;
    let mut command = headless();
    command
        .args([
            "coordinator",
            "--node",
            "lan",
            "--name",
            "desk",
            "--port",
            "0",
            "--state",
        ])
        .arg(dir.path().join("desk"))
        .arg("--confine-programs")
        .arg(dir.path());
    let home = start(command);
    home.line_starting("listening ");
    let run = |name: &str, code: &str| -> anyhow::Result<Output> {
        let mut worker = headless();
        worker.args(["worker", "--join", code]);
        let argv: Vec<_> = worker.get_args().collect();
        assert_eq!(argv, ["worker", "--join", code]);
        let payload = URL_SAFE_NO_PAD.decode(code.strip_prefix("L.").unwrap())?;
        assert_eq!(payload.len(), 22);
        assert_eq!(payload[18..], [127, 0, 0, 1]);
        assert!(code.parse::<orbist_protocol::PairingOffer>().is_err());
        Ok(worker
            .args(["--once", "--state"])
            .arg(dir.path().join(name))
            .arg("--confine-programs")
            .arg(dir.path())
            .output()?)
    };
    for name in ["one", "two"] {
        home.line_starting("████");
        let code = home.line_starting("orbist worker --join ");
        let output = run(name, &code)?;
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("enrolled"));
        assert_eq!(warnings(&output), 0);
        assert!(home.line_starting("session worker-").ends_with(": ok"));
        let replay = run("thief", &code)?;
        assert!(!replay.status.success());
        assert!(String::from_utf8_lossy(&replay.stderr).contains("used pairing code"));
    }
    Ok(())
}
