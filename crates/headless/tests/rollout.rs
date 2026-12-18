#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic, dead_code)]

#[path = "../../engine/tests/support/release.rs"]
mod release;

#[path = "support/ports.rs"]
mod ports;

use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    time::Duration,
};

use ports::free_address;
use release::{Published, publish};

const RELEASE: &str = "#!/bin/sh\n\
for argument; do [ \"$argument\" = --version ] && echo \"orbist 0.2.0\" && exit 0; done\n\
echo \"restarted 0.2.0\"\n\
exec \"$0.real\" \"$@\" --installed-version 0.2.0\n";

struct Node {
    program: PathBuf,
    child: Child,
    lines: Receiver<String>,
}

impl Node {
    fn line_starting(&self, prefix: &str) -> String {
        loop {
            let line = self
                .lines
                .recv_timeout(Duration::from_secs(300))
                .unwrap_or_else(|error| panic!("no line starting {prefix:?}: {error}"));
            if let Some(rest) = line.strip_prefix(prefix) {
                return rest.to_owned();
            }
        }
    }

    fn updated(&self) -> bool {
        fs::read_to_string(&self.program).is_ok_and(|content| content == RELEASE)
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

fn node(
    root: &Path,
    command: &str,
    name: &str,
    address: &str,
    release: &Published,
    flags: &[String],
) -> Node {
    let directory = root.join(name);
    let programs = directory.join("programs");
    fs::create_dir_all(&programs).unwrap();
    let program = directory.join("orbist");
    for copy in [&program, &directory.join("orbist.real")] {
        fs::copy(env!("CARGO_BIN_EXE_orbist-headless"), copy).unwrap();
        fs::set_permissions(copy, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let port = address.rsplit(':').next().unwrap();
    let mut launch = Command::new(&program);
    launch
        .args([command, "--node", "loopback", "--name", name])
        .args(["--tailnet", "acme", "--port", port, "--state"])
        .arg(directory.join("state"))
        .arg("--confine-programs")
        .arg(programs)
        .args(["--update-manifest", &release.url])
        .args(["--update-key", &release.key])
        .args(flags)
        .stdout(Stdio::piped());
    let mut child = spawn_copied(&mut launch);
    let output = BufReader::new(child.stdout.take().unwrap());
    let (sender, lines) = channel();
    std::thread::spawn(move || {
        for line in output.lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    Node {
        program,
        child,
        lines,
    }
}

fn follower(home: &str, peer: Option<String>, automatic: bool) -> Vec<String> {
    let mut flags = vec!["--home".to_owned(), format!("desk={home}")];
    flags.extend(
        peer.into_iter()
            .flat_map(|peer| ["--peer".to_owned(), peer]),
    );
    if automatic {
        flags.push("--update-automatic".to_owned());
    }
    flags
}

#[test]
fn a_coordinator_process_rolls_a_release_onto_its_members() {
    let root = tempfile::tempdir().unwrap();
    let release = publish(RELEASE, false, false).expect("publish test feed");
    let [desk, spare, judge] = [free_address(), free_address(), free_address()];
    let standby = node(
        root.path(),
        "standby",
        "spare",
        &spare,
        &release,
        &follower(&desk, Some(format!("judge={judge}")), true),
    );
    let witness = node(
        root.path(),
        "witness",
        "judge",
        &judge,
        &release,
        &follower(&desk, Some(format!("spare={spare}")), true),
    );
    standby.line_starting("listening ");
    witness.line_starting("listening ");

    let home = node(
        root.path(),
        "coordinator",
        "desk",
        &desk,
        &release,
        &[
            "--standby".to_owned(),
            format!("spare={spare}"),
            "--witness".to_owned(),
            format!("judge={judge}"),
            "--update-automatic".to_owned(),
            "--update-interval".to_owned(),
            "1".to_owned(),
        ],
    );

    let rollout = home.line_starting("rollout ");
    assert!(rollout.starts_with("0.2.0, stable, "), "{rollout}");
    assert!(
        rollout.ends_with("quorum retained, authority desk"),
        "{rollout}"
    );
    for member in [&standby, &witness, &home] {
        member.line_starting("restarted 0.2.0");
        assert!(member.updated(), "{}", member.program.display());
    }
}

#[test]
fn a_two_machine_fleet_is_not_rolled_automatically() {
    let root = tempfile::tempdir().unwrap();
    let release = publish(RELEASE, false, false).expect("publish test feed");
    let [desk, spare] = [free_address(), free_address()];
    let standby = node(
        root.path(),
        "standby",
        "spare",
        &spare,
        &release,
        &follower(&desk, None, true),
    );
    standby.line_starting("listening ");

    let home = node(
        root.path(),
        "coordinator",
        "desk",
        &desk,
        &release,
        &[
            "--standby".to_owned(),
            format!("spare={spare}"),
            "--update-automatic".to_owned(),
            "--update-interval".to_owned(),
            "1".to_owned(),
        ],
    );

    assert_eq!(
        home.line_starting("rollout "),
        "spare, lost quorum, manual upgrade, desk, restarting it would lose quorum, manual upgrade"
    );
    home.line_starting("rollout ");
    assert!(!home.updated());
    assert!(!standby.updated());
}

#[test]
fn a_member_that_did_not_opt_in_refuses_the_rollout() {
    let root = tempfile::tempdir().unwrap();
    let release = publish(RELEASE, false, false).expect("publish test feed");
    let [desk, spare, judge] = [free_address(), free_address(), free_address()];
    let standby = node(
        root.path(),
        "standby",
        "spare",
        &spare,
        &release,
        &follower(&desk, Some(format!("judge={judge}")), true),
    );
    let witness = node(
        root.path(),
        "witness",
        "judge",
        &judge,
        &release,
        &follower(&desk, Some(format!("spare={spare}")), false),
    );
    standby.line_starting("listening ");
    witness.line_starting("listening ");

    let home = node(
        root.path(),
        "coordinator",
        "desk",
        &desk,
        &release,
        &[
            "--standby".to_owned(),
            format!("spare={spare}"),
            "--witness".to_owned(),
            format!("judge={judge}"),
            "--update-automatic".to_owned(),
            "--update-interval".to_owned(),
            "1".to_owned(),
        ],
    );

    assert_eq!(
        home.line_starting("rollout "),
        "judge, worker refused, manual upgrade"
    );
    standby.line_starting("restarted 0.2.0");
    assert!(!witness.updated());
}

fn crew(automatic: bool) -> std::io::Result<(tempfile::TempDir, Published, Node, Node)> {
    let root = tempfile::tempdir()?;
    let release = publish(RELEASE, false, false)?;
    let [desk, bench] = [free_address(), free_address()];
    let home = node(
        root.path(),
        "coordinator",
        "desk",
        &desk,
        &release,
        &[
            "--offer".to_owned(),
            "box=worker".to_owned(),
            "--update-automatic".to_owned(),
            "--update-interval".to_owned(),
            "1".to_owned(),
        ],
    );
    let token = home
        .line_starting("offer box ")
        .trim_start_matches("offer box ")
        .to_owned();
    let mut flags = vec!["--join".to_owned(), token];
    if automatic {
        flags.push("--update-automatic".to_owned());
    } else {
        flags.extend(["--update-interval".to_owned(), "3600".to_owned()]);
    }
    let worker = node(root.path(), "worker", "box", &bench, &release, &flags);
    Ok((root, release, home, worker))
}

#[test]
fn a_rollout_brings_an_opted_in_worker_to_the_coordinator_version() {
    let (_root, _release, home, worker) = crew(true).expect("start crew");
    home.line_starting("restarted 0.2.0");
    home.line_starting("worker box matches 0.2.0");
    assert!(worker.updated());
}

#[test]
fn a_worker_that_did_not_opt_in_is_named_for_manual_upgrade() {
    let (_root, _release, home, worker) = crew(false).expect("start crew");
    home.line_starting("restarted 0.2.0");
    assert_eq!(
        home.line_starting("worker box: "),
        "updates are not automatic on this computer, manual upgrade"
    );
    assert!(!worker.updated());
}

fn spawn_copied(launch: &mut Command) -> std::process::Child {
    for _ in 0..50 {
        match launch.spawn() {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            result => return result.unwrap(),
        }
    }
    launch.spawn().unwrap()
}
