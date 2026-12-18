#![allow(clippy::expect_used)]
#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::TestAppContext;
use orbist_desktop::card::Chip;
use orbist_desktop::live::{Home, LiveWorkspace, service};
use orbist_desktop::model::{CrewState, Workspace};
use orbist_desktop::sources::ProjectSource;
use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_engine::execution::Programs;
use orbist_engine::work;
use orbist_headless::testing::Embedded;

const ASKS: &str = r#"#!/bin/sh
[ "$1" = --version ] && echo 9.9 && exit 0
read line
echo '{"type":"system","subtype":"init","session_id":"s1"}'
echo '{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"cargo publish"}}}'
read answer
while [ ! -f "${0%/*}/finish" ]; do /bin/sleep 0.05; done
echo '{"type":"result","is_error":false,"session_id":"s1","result":"published"}'
"#;

struct Service(u32);

impl Drop for Service {
    fn drop(&mut self) {
        Command::new("kill").arg(self.0.to_string()).status().ok();
    }
}

fn start(folder: &Path, programs: &Path) -> Option<Service> {
    launched(folder, programs, true)
}

fn start_by_hand(folder: &Path, programs: &Path) -> Option<Service> {
    launched(folder, programs, false)
}

fn launched(folder: &Path, programs: &Path, marked: bool) -> Option<Service> {
    let programs = programs.to_string_lossy();
    let prefix: &[&str] = if marked {
        &["--headless", "coordinator", "--desktop-started"]
    } else {
        &["--headless", "coordinator"]
    };
    service::launch(
        Path::new(env!("CARGO_BIN_EXE_orbist")),
        prefix,
        folder,
        &service::nodes(false, false),
        &["--confine-programs", &programs],
    )
    .expect("a running service")
    .started
    .map(Service)
}

fn agent(folder: &Path) -> PathBuf {
    let bin = folder.join("bin");
    fs::create_dir_all(&bin).expect("a bin folder");
    let program = bin.join("claude");
    fs::write(&program, ASKS).expect("a fake agent");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
    bin
}

fn until(home: &Rc<Home>, ready: impl Fn(&LiveWorkspace) -> bool) -> LiveWorkspace {
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        home.settle();
        let workspace = LiveWorkspace::new(Rc::clone(home));
        if ready(&workspace) {
            return workspace;
        }
        assert!(Instant::now() < deadline, "the run never got there");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
fn work_continues_when_the_window_closes(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let (data, bin) = (folder.path().join("data"), agent(folder.path()));
    let _service = start(&data, &bin).expect("a new service");
    assert!(start(&data, &bin).is_none());

    let home = Home::connect(&data, &data).expect("a client");
    home.settle();
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "publish"));
    let asked = until(&home, |workspace| {
        workspace
            .deck("global")
            .iter()
            .any(|card| card.chip == Chip::RequiredAction)
    });
    let card = asked.deck("global").remove(0);
    assert_eq!(card.lead, "Claude wants to run `cargo publish`");
    asked
        .decide(&card, "Allow once", false)
        .expect("the answer is taken");
    drop(asked);
    drop(home);

    fs::write(bin.join("finish"), "").expect("the agent may finish");
    let home = Home::connect(&data, &data).expect("a second client");
    let settled = until(&home, |workspace| {
        workspace.first_mates()[0].crew[0].state == CrewState::Landed
    });
    assert_eq!(settled.first_mates()[0].crew[0].note, "published");
    assert!(
        settled
            .deck("global")
            .iter()
            .all(|card| card.chip != Chip::RequiredAction)
    );
    let (_shell, cx) = common::open_with(cx, Rc::new(settled));
    common::press(cx, "enter");
    common::press(cx, &common::primary_key("j"));
    common::assert_seen(cx, &["Note, publish"]);
}

#[test]
fn saved_data_carries_over_to_the_service_and_is_never_overwritten() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let (data, bin) = (folder.path().join("data"), agent(folder.path()));
    let notes = folder.path().join("notes");
    fs::create_dir_all(&notes).expect("a project folder");
    {
        let earlier = Embedded::start(&data, Programs::none()).expect("a service");
        let home = Home::connect(&data, &data).expect("a client");
        home.settle();
        home.add_project(&notes.to_string_lossy(), "Keep notes")
            .expect("add project");
        home.settle();
        earlier
            .run(|engine| work::select(engine, "captain", NavigationTarget::Project(ProjectId(1))))
            .expect("the service answers")
            .expect("the view the earlier desktop saved");
    }
    let (old, new) = (data.join("home.redb"), data.join("orbist.redb"));
    fs::rename(&new, &old).expect("data as the earlier desktop kept it");

    let _service = start(&data, &bin).expect("a new service");
    assert!(!old.exists());
    let home = Home::connect(&data, &data).expect("a client");
    home.settle();
    assert_eq!(home.projects()[0].project.name, "notes");
    let resume = LiveWorkspace::new(Rc::clone(&home))
        .resume()
        .expect("a saved view");
    assert_eq!(resume.active, "project/1");

    let kept = folder.path().join("kept");
    fs::create_dir_all(&kept).expect("a folder");
    fs::write(kept.join("home.redb"), "old").expect("old data");
    fs::write(kept.join("orbist.redb"), "new").expect("new data");
    service::adopt(&kept).expect("nothing to carry");
    assert_eq!(fs::read(kept.join("home.redb")).expect("old data"), b"old");
    assert_eq!(
        fs::read(kept.join("orbist.redb")).expect("new data"),
        b"new"
    );
}

#[test]
fn a_configured_tailnet_node_is_preferred_to_loopback() {
    assert_eq!(service::nodes(true, true)[0], ["--node", "embedded"]);
    assert_eq!(service::nodes(true, true)[1][1], "loopback");
    assert_eq!(service::nodes(false, true)[0], ["--node", "system"]);
    assert_eq!(service::nodes(false, false)[0][1], "loopback");
}

fn start_debug(folder: &Path, programs: &Path, traces: &Path) -> Service {
    fs::create_dir_all(folder).expect("a state folder");
    let log = fs::File::options()
        .create(true)
        .append(true)
        .open(folder.join("service.log"))
        .expect("a service log");
    let programs = programs.to_string_lossy();
    let mut child = Command::new(env!("CARGO_BIN_EXE_orbist"))
        .args([
            "--debug",
            "--headless",
            "coordinator",
            "--desktop-started",
            "--node",
            "loopback",
            "--tailnet",
            "local",
            "--port",
            "0",
            "--name",
            "This computer",
            "--state",
        ])
        .arg(folder)
        .args(["--confine-programs", &programs])
        .env("ORBIST_TRACE_DIR", traces)
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().expect("stdout log"))
        .stderr(log)
        .spawn()
        .expect("a debug service");
    let deadline = Instant::now() + Duration::from_secs(60);
    let socket = folder.join("local.sock");
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        assert!(
            child.try_wait().expect("child status").is_none(),
            "debug service exited before answering"
        );
        assert!(Instant::now() < deadline, "debug service did not answer");
        std::thread::sleep(Duration::from_millis(50));
    }
    let id = child.id();
    std::thread::spawn(move || child.wait());
    Service(id)
}

fn run_debug_child(directory: &Path) -> anyhow::Result<()> {
    let _guard = orbist_trace::start("desktop")?;
    let home = Home::connect(directory, directory)?;
    exercise_turn(&home)
}

fn exercise_turn(home: &Rc<Home>) -> anyhow::Result<()> {
    home.settle();
    let workspace = LiveWorkspace::new(Rc::clone(home));
    assert!(workspace.ask("global", "test from the window"));
    let asked = until(home, |workspace| {
        workspace
            .deck("global")
            .iter()
            .any(|card| card.chip == Chip::RequiredAction)
    });
    asked
        .decide(&asked.deck("global")[0], "Allow once", false)
        .map_err(anyhow::Error::msg)?;
    until(home, |workspace| {
        workspace.first_mates()[0].crew[0].state == CrewState::Landed
    });
    Ok(())
}

fn read_single_trace(traces: &Path) -> anyhow::Result<Vec<serde_json::Value>> {
    let files = traces.read_dir()?.collect::<Result<Vec<_>, _>>()?;
    assert_eq!(files.len(), 1);
    let log = fs::read_to_string(files[0].path())?;
    log.lines()
        .map(serde_json::from_str)
        .collect::<Result<Vec<serde_json::Value>, _>>()
        .map_err(Into::into)
}

#[test]
fn debug_window_collects_an_existing_services_turn() -> anyhow::Result<()> {
    const CHILD: &str = "ORBIST_TEST_TRACE_SERVICE";
    if let Some(directory) = std::env::var_os(CHILD) {
        return run_debug_child(Path::new(&directory));
    }

    let folder = tempfile::tempdir()?;
    let data = folder.path().join("data");
    let bin = agent(folder.path());
    fs::write(bin.join("finish"), "")?;
    let service_traces = folder.path().join("service-traces");
    let service = start_debug(&data, &bin, &service_traces);
    let traces = folder.path().join("traces");
    let status = Command::new(std::env::current_exe()?)
        .args(["--exact", "debug_window_collects_an_existing_services_turn"])
        .env(CHILD, &data)
        .env("ORBIST_TRACE_DIR", &traces)
        .status()?;
    assert!(status.success());
    let rows = read_single_trace(&traces)?;
    assert!(
        rows.iter()
            .any(|row| row["event"] == "chat.user"
                && row["fields"]["text"] == "test from the window")
    );
    assert!(rows.iter().any(|row| row["event"] == "chat.assistant"
        && row["fields"]["text"] == "published"
        && row["fields"]["coordinator_pid"] == service.0));
    let desktop = rows
        .iter()
        .find(|row| row["event"] == "desktop.ask")
        .expect("ask");
    assert!(rows.iter().any(|row| row["event"] == "service.request"
        && row["fields"]["request"].is_string()
        && row["fields"]["request"] == desktop["fields"]["request"]));
    assert!(rows.iter().any(|row| row["event"] == "machine.snapshot"));
    assert_eq!(rows.last().expect("trace closed")["event"], "process.exit");
    Ok(())
}

#[test]
fn debug_window_gets_trace_off_from_non_debug_service() -> anyhow::Result<()> {
    const CHILD: &str = "ORBIST_TEST_TRACE_OFF_SERVICE";
    if let Some(directory) = std::env::var_os(CHILD) {
        return run_debug_child(Path::new(&directory));
    }

    let folder = tempfile::tempdir()?;
    let data = folder.path().join("data");
    let bin = agent(folder.path());
    fs::write(bin.join("finish"), "")?;
    let _service = start(&data, &bin).expect("a new service");
    let traces = folder.path().join("traces");
    let status = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "debug_window_gets_trace_off_from_non_debug_service",
        ])
        .env(CHILD, &data)
        .env("ORBIST_TRACE_DIR", &traces)
        .status()?;
    assert!(status.success());
    let rows = read_single_trace(&traces)?;
    assert!(rows.iter().any(|row| {
        row["event"] == "trace.off" && row["fields"]["reason"] == "service_not_debug"
    }));
    assert!(!rows.iter().any(|row| row["event"] == "chat.assistant"));
    assert!(!rows.iter().any(|row| row["event"] == "service.request"));
    assert_eq!(rows.last().expect("trace closed")["event"], "process.exit");
    Ok(())
}

const SUPERVISED: &str = "ORBIST_TEST_SUPERVISED";

fn supervised_child(root: &Path) -> anyhow::Result<()> {
    let data = root.join("data");
    let program = root.join("launch");
    let scenario = std::env::var("ORBIST_TEST_SCENARIO")?;
    let _guard = (scenario != "plain")
        .then(|| orbist_trace::start("desktop"))
        .transpose()?;
    let folder = data.clone();
    let home = Home::supervised(
        &data,
        Box::new(move || service::find_or_start_with(&program, &folder)),
    )?;
    home.settle();
    if matches!(scenario.as_str(), "busy" | "installed" | "hand") {
        let notice = until(&home, |workspace| {
            workspace
                .service()
                .is_some_and(|notice| notice.text.contains("tracing is off"))
        })
        .service()
        .expect("service notice");
        assert_eq!(notice.retry, scenario == "busy");
        if scenario == "busy" {
            assert_ne!(notice.pauses, [] as [String; 0]);
        } else {
            assert!(notice.text.contains("On the host"));
        }
        return Ok(());
    }
    if scenario == "idle" {
        until(&home, |workspace| {
            root.join("starts").exists() && workspace.connected()
        });
    }
    exercise_turn(&home)
}

#[test]
fn supervised_debug_launch_collects_coordinator_events() -> anyhow::Result<()> {
    if let Some(root) = std::env::var_os(SUPERVISED) {
        return supervised_child(Path::new(&root));
    }
    for scenario in ["fresh", "idle", "busy", "installed", "plain", "hand"] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let bin = agent(root);
        fs::write(bin.join("finish"), "")?;
        let data = root.join("data");
        let _old = match scenario {
            "idle" | "busy" => start(&data, &bin),
            "installed" => start_by_hand(&root.join("orbist/coordinator"), &bin),
            "hand" => start_by_hand(&data, &bin),
            "plain" => Some(start_debug(&data, &bin, &root.join("service-traces"))),
            _ => None,
        };
        if scenario == "busy" {
            let home = Home::connect(&data, &data)?;
            home.settle();
            assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "publish"));
            until(&home, |workspace| {
                workspace
                    .deck("global")
                    .iter()
                    .any(|card| card.chip == Chip::RequiredAction)
            });
        }
        let program = root.join("launch");
        fs::write(
            &program,
            r#"#!/bin/sh
case " $* " in *" --node system "*) exit 1;; esac
echo "$$ $*" >> "$ORBIST_TEST_SUPERVISED/starts"
export ORBIST_TRACE_DIR="$ORBIST_TEST_SUPERVISED/service-traces"
exec "$ORBIST_TEST_BINARY" "$@" --confine-programs "$ORBIST_TEST_SUPERVISED/bin"
"#,
        )?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let traces = root.join("traces");
        let output = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "supervised_debug_launch_collects_coordinator_events",
                "--nocapture",
            ])
            .env(SUPERVISED, root)
            .env("ORBIST_TEST_SCENARIO", scenario)
            .env("ORBIST_TEST_BINARY", env!("CARGO_BIN_EXE_orbist"))
            .env("HOME", root)
            .env("XDG_STATE_HOME", root)
            .env_remove("TS_AUTH_KEY")
            .env("ORBIST_TRACE_DIR", &traces)
            .output()?;
        let starts = fs::read_to_string(root.join("starts")).unwrap_or_default();
        let _services = starts
            .lines()
            .filter_map(|line| line.split_whitespace().next()?.parse().ok().map(Service))
            .collect::<Vec<_>>();
        assert!(output.status.success(), "{scenario}: {output:?}");
        if scenario == "plain" {
            assert!(!traces.exists());
            assert_eq!(starts.len(), 0);
            assert!(orbist_desktop::live::answers(&data));
            continue;
        }
        let rows = read_single_trace(&traces)?;
        let count = |event: &str| rows.iter().filter(|row| row["event"] == event).count();
        if matches!(scenario, "busy" | "installed" | "hand") {
            assert!(String::from_utf8_lossy(&output.stderr).contains("tracing is off"));
            assert_eq!(starts.len(), 0);
            assert_eq!(count("desktop.service_restarting"), 0);
            assert_eq!(
                count("desktop.idle_shutdown"),
                usize::from(matches!(scenario, "busy" | "hand"))
            );
            let served = if scenario != "installed" {
                data
            } else {
                root.join("orbist/coordinator")
            };
            assert!(orbist_desktop::live::answers(&served));
            continue;
        }
        assert!(
            rows.iter()
                .any(|row| row["event"] == "chat.assistant"
                    && row["fields"]["source"] == "coordinator"),
            "missing coordinator events, {scenario}"
        );
        assert_eq!(
            count("desktop.service_restarting"),
            usize::from(scenario == "idle")
        );
        assert_eq!(count("service.started"), 1);
        assert!(starts.contains("--headless --debug coordinator"));
    }
    Ok(())
}
