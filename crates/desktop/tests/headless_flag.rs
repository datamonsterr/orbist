#![allow(clippy::expect_used)]

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn read_trace(directory: &Path) -> Vec<Value> {
    let entries: Vec<_> = fs::read_dir(directory)
        .expect("trace directory is readable")
        .collect::<Result<_, _>>()
        .expect("trace entries are readable");
    assert_eq!(entries.len(), 1, "expected one trace file: {entries:?}");
    let content = fs::read_to_string(entries[0].path()).expect("trace file is readable");
    content
        .lines()
        .map(|line| serde_json::from_str(line).expect("trace line is valid json"))
        .collect()
}

#[test]
fn version_runs_without_a_display() {
    let ran = Command::new(env!("CARGO_BIN_EXE_orbist"))
        .arg("--version")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("the binary runs");
    assert!(ran.status.success(), "{ran:?}");
    assert_eq!(
        ran.stdout,
        concat!("orbist ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
    );
}

#[test]
fn help_advertises_debug_and_headless() {
    let ran = Command::new(env!("CARGO_BIN_EXE_orbist"))
        .arg("--help")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("the binary runs");
    let text = String::from_utf8_lossy(&ran.stdout);
    assert!(ran.status.success(), "{ran:?}");
    assert!(text.contains("--debug"), "{text}");
    assert!(text.contains("--headless"), "{text}");
    assert!(text.contains("--version"), "{text}");
    assert!(text.contains("--snapshot"), "{text}");
    assert!(text.contains("orbist --headless --help"), "{text}");
    assert!(text.contains("orbist worker --join <code>"), "{text}");
}

#[test]
fn the_installed_binary_runs_headless_as_installers_say() {
    let ran = Command::new(env!("CARGO_BIN_EXE_orbist"))
        .args(["--headless", "--help"])
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("the binary runs");
    let text = String::from_utf8_lossy(&ran.stdout);
    assert!(ran.status.success(), "{ran:?}");
    assert!(text.contains("coordinator"), "{text}");
    assert!(text.contains("--debug"), "{text}");
}

#[test]
fn a_service_unit_from_the_installed_binary_restarts_it_headless() {
    let ran = Command::new(env!("CARGO_BIN_EXE_orbist"))
        .args([
            "--headless",
            "service-unit",
            "--platform",
            "linux",
            "coordinator",
        ])
        .output()
        .expect("the binary runs");
    let unit = String::from_utf8_lossy(&ran.stdout);
    assert!(
        unit.contains("\" \"--headless\" \"coordinator\""),
        "{unit}{ran:?}"
    );
}

#[test]
fn debug_flag_works_before_and_after_headless() {
    for args in [
        [
            "--debug",
            "--headless",
            "service-unit",
            "--platform",
            "linux",
            "coordinator",
        ],
        [
            "--headless",
            "--debug",
            "service-unit",
            "--platform",
            "linux",
            "coordinator",
        ],
    ] {
        let traces = tempfile::tempdir().expect("tempdir");
        let ran = Command::new(env!("CARGO_BIN_EXE_orbist"))
            .args(args)
            .env("ORBIST_TRACE_DIR", traces.path())
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .output()
            .expect("the binary runs");
        assert!(ran.status.success(), "{args:?}: {ran:?}");
        let stdout = String::from_utf8_lossy(&ran.stdout);
        let stderr = String::from_utf8_lossy(&ran.stderr);
        assert!(
            stdout.contains("\" \"--headless\" \"coordinator\""),
            "{args:?}: {stdout}"
        );
        assert!(stderr.contains("Orbist trace "), "{args:?}: {stderr}");
        let events = read_trace(traces.path());
        assert_eq!(events[0]["event"], "process.start");
        assert_eq!(events[0]["fields"]["mode"], "service-unit");
        assert!(events.iter().any(|row| row["event"] == "headless.started"));
        assert!(events.iter().any(|row| row["event"] == "headless.finished"));
        assert_eq!(
            events.last().expect("at least one event")["event"],
            "process.exit"
        );
    }
}

#[test]
fn service_unit_preserves_trailing_debug_argument() {
    let traces = tempfile::tempdir().expect("tempdir");
    let ran = Command::new(env!("CARGO_BIN_EXE_orbist"))
        .args([
            "--headless",
            "service-unit",
            "--platform",
            "linux",
            "coordinator",
            "--debug",
        ])
        .env("ORBIST_TRACE_DIR", traces.path())
        .output()
        .expect("the binary runs");
    assert!(ran.status.success(), "{ran:?}");
    let unit = String::from_utf8_lossy(&ran.stdout);
    assert!(
        unit.contains("\" \"--headless\" \"coordinator\" \"--debug\""),
        "{unit}{ran:?}"
    );
    let entries: Vec<_> = fs::read_dir(traces.path())
        .expect("trace dir readable")
        .collect::<Result<_, _>>()
        .expect("entries readable");
    assert!(entries.is_empty(), "unexpected traces: {entries:?}");
}

#[test]
fn debug_startup_failure_reports_error_for_desktop_and_headless_defaults() {
    let folder = tempfile::tempdir().expect("tempdir");
    let blocked = folder.path().join("not-a-dir");
    fs::write(&blocked, "file").expect("blocking file");
    for args in [
        &["--debug"][..],
        &["--debug", "--headless"][..],
        &["--headless", "--debug"][..],
    ] {
        let ran = Command::new(env!("CARGO_BIN_EXE_orbist"))
            .args(args)
            .env("ORBIST_TRACE_DIR", &blocked)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .output()
            .expect("the binary runs");
        assert!(!ran.status.success(), "{args:?}: {ran:?}");
        let stderr = String::from_utf8_lossy(&ran.stderr);
        assert!(
            stderr.contains("Cannot start debug trace"),
            "{args:?}: {stderr}"
        );
    }
}

fn headless(state: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_orbist"))
        .args(args)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_STATE_HOME", state)
        .output()
        .expect("the binary runs")
}

#[test]
fn bare_headless_says_it_starts_the_coordinator() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    let state = tempfile::tempdir().expect("state directory");
    let mut child = Command::new(env!("CARGO_BIN_EXE_orbist"))
        .arg("--headless")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_STATE_HOME", state.path())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary runs");
    let stderr = child.stderr.take().expect("piped stderr");
    let mut seen = String::new();
    for line in BufReader::new(stderr).lines() {
        let line = line.expect("stderr line");
        seen.push_str(&line);
        seen.push('\n');
        if line.starts_with("Starting the coordinator; state directory") {
            break;
        }
    }
    child.kill().expect("the coordinator stops");
    child.wait().expect("the coordinator is reaped");
    assert!(
        seen.starts_with("No subcommand given; starting the coordinator."),
        "{seen}"
    );
    assert!(seen.contains("orbist --headless --help"), "{seen}");
    assert!(
        seen.contains("Starting the coordinator; state directory"),
        "{seen}"
    );
    let named = headless(state.path(), &["--headless", "worker", "--help"]);
    assert!(!String::from_utf8_lossy(&named.stderr).contains("No subcommand given"));
}

#[test]
fn a_taken_coordinator_port_names_the_address_and_the_fix() {
    let state = tempfile::tempdir().expect("state directory");
    let taken = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    let address = taken.local_addr().expect("the bound address");
    let port = address.port().to_string();
    let ran = headless(
        state.path(),
        &[
            "--headless",
            "coordinator",
            "--node",
            "loopback",
            "--port",
            &port,
            "--tailnet",
            "test",
        ],
    );
    let text = String::from_utf8_lossy(&ran.stderr);
    assert!(!ran.status.success(), "{text}");
    assert!(
        text.contains(&format!("cannot listen on {address}")),
        "{text}"
    );
    assert!(
        text.contains("Another Orbist coordinator may already be running"),
        "{text}"
    );
    assert!(text.contains("--port"), "{text}");
}
