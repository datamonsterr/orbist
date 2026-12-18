#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod support;

use orbist_cloud::*;
use serde_json::json;
use std::sync::{Arc, Mutex};
use support::{Seen, http, json as reply};

type Test = Result<(), Box<dyn std::error::Error>>;

fn vault(entries: &[(&str, &str)]) -> Result<Arc<MemorySecrets>, Reason> {
    let vault = MemorySecrets::default();
    for (name, value) in entries {
        vault.set(name, value)?;
    }
    Ok(Arc::new(vault))
}

use std::path::Path;

#[derive(Default)]
struct Engine {
    volume: Option<String>,
    container: bool,
    running: bool,
    image: bool,
}

fn spec(volume: &str) -> DockerSpec {
    DockerSpec {
        image: "registry.example/orbist-sync:1".into(),
        container: "orbist-sync".into(),
        volume: volume.into(),
        host_port: 8787,
        token: "docker-token".into(),
    }
}

fn engine_script(state: Arc<Mutex<Engine>>) -> support::Script {
    Box::new(move |seen: &Seen| {
        let mut engine = state.lock().expect("engine");
        match (seen.method.as_str(), seen.path.as_str()) {
            ("GET", "/volumes/orbist-data") => match &engine.volume {
                Some(label) => reply(
                    200,
                    &json!({"Name": "orbist-data", "Labels": {"orbist.instance": label}}),
                ),
                None => reply(404, &json!({"message": "no such volume"})),
            },
            ("POST", "/volumes/create") => {
                engine.volume = seen.json()["Labels"]["orbist.instance"]
                    .as_str()
                    .map(str::to_owned);
                reply(201, &json!({"Name": "orbist-data"}))
            }
            ("GET", "/containers/orbist-sync/json") => {
                if engine.container {
                    reply(
                        200,
                        &json!({
                            "Id": "abc123",
                            "State": {"Running": engine.running},
                            "Mounts": [{"Name": "orbist-data", "Destination": "/data"}],
                            "Config": {"Labels": {"orbist.instance": "4"}}
                        }),
                    )
                } else {
                    reply(404, &json!({"message": "no such container"}))
                }
            }
            ("POST", "/containers/create?name=orbist-sync") => {
                if engine.image {
                    engine.container = true;
                    reply(201, &json!({"Id": "abc123"}))
                } else {
                    reply(404, &json!({"message": "no such image"}))
                }
            }
            ("POST", "/images/create?fromImage=registry.example/orbist-sync:1") => {
                engine.image = true;
                (200, b"{}".to_vec())
            }
            ("POST", "/containers/abc123/start") => {
                engine.running = true;
                (204, vec![])
            }
            _ => (404, vec![]),
        }
    })
}

fn platform(path: &Path, volume: &str) -> Result<DockerEngine, Reason> {
    DockerEngine::new(
        Box::new(UnixSocket(path.to_owned())),
        vault(&[("docker-token", "container-secret")])?,
        spec(volume),
        Id::new(4)?,
    )
}

#[test]
fn docker_provisions_one_container_on_a_named_volume() -> Test {
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("docker.sock");
    let state = Arc::new(Mutex::new(Engine::default()));
    let server = support::unix(&socket, engine_script(state.clone()));
    let mut engine = platform(&socket, "orbist-data")?;
    let destination = Destination {
        kind: ProviderKind::Docker,
        instance: Id::new(4)?,
    };
    let volume = engine.ensure(destination, Binding::Volume)?;
    let container = engine.ensure(destination, Binding::Container)?;
    assert_ne!(volume, container);

    let calls: Vec<_> = server
        .requests()
        .iter()
        .map(|s| format!("{} {}", s.method, s.path))
        .collect();
    assert_eq!(
        calls,
        [
            "GET /volumes/orbist-data",
            "POST /volumes/create",
            "GET /volumes/orbist-data",
            "GET /containers/orbist-sync/json",
            "POST /containers/create?name=orbist-sync",
            "POST /images/create?fromImage=registry.example/orbist-sync:1",
            "POST /containers/create?name=orbist-sync",
            "POST /containers/abc123/start",
        ]
    );
    let seen = server.requests();
    assert_eq!(
        seen[1].json(),
        json!({"Name": "orbist-data", "Driver": "local", "Labels": {"orbist.instance": "4"}})
    );
    let create = seen[6].json();
    assert_eq!(create["Image"], "registry.example/orbist-sync:1");
    assert_eq!(
        create["Env"],
        json!([
            "ORBIST_DB=/data/orbist.sqlite",
            "ORBIST_TOKEN=container-secret"
        ])
    );
    assert_eq!(
        create["HostConfig"]["Mounts"],
        json!([{"Type": "volume", "Source": "orbist-data", "Target": "/data"}])
    );
    assert_eq!(
        create["HostConfig"]["PortBindings"],
        json!({"8787/tcp": [{"HostIp": "127.0.0.1", "HostPort": "8787"}]})
    );
    assert_eq!(
        create["HostConfig"]["RestartPolicy"],
        json!({"Name": "unless-stopped"})
    );
    assert_eq!(engine.data_url(), "http://127.0.0.1:8787");
    engine.running()?;

    let before = server.requests().len();
    let mut again = platform(&socket, "orbist-data")?;
    assert_eq!(again.ensure(destination, Binding::Container)?, container);
    assert!(
        server.requests()[before..]
            .iter()
            .all(|s| s.method == "GET")
    );
    state.lock().expect("engine").container = false;
    let mut recreated = platform(&socket, "orbist-data")?;
    assert_eq!(recreated.ensure(destination, Binding::Volume)?, volume);
    assert_eq!(
        recreated.ensure(destination, Binding::Container)?,
        container
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|r| r.path == "/volumes/create")
            .count(),
        1
    );
    recreated.running()?;
    Ok(())
}

#[test]
fn docker_refuses_a_foreign_volume_and_starts_a_stopped_container() -> Test {
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("docker.sock");
    let state = Arc::new(Mutex::new(Engine {
        volume: Some("99".into()),
        ..Engine::default()
    }));
    let server = support::unix(&socket, engine_script(state.clone()));
    let mut engine = platform(&socket, "orbist-data")?;
    let destination = Destination {
        kind: ProviderKind::Docker,
        instance: Id::new(4)?,
    };
    assert_eq!(
        engine.ensure(destination, Binding::Volume).unwrap_err(),
        Reason::Conflict
    );
    assert_eq!(
        engine.ensure(destination, Binding::Container).unwrap_err(),
        Reason::Conflict
    );
    assert!(!server.requests().iter().any(|s| s.method == "POST"));
    assert_eq!(
        engine.ensure(destination, Binding::Session).unwrap_err(),
        Reason::Unsupported
    );

    {
        let mut engine = state.lock().expect("engine");
        engine.volume = Some("4".into());
        engine.container = true;
        engine.running = false;
    }
    let mut stopped = platform(&socket, "orbist-data")?;
    stopped.ensure(destination, Binding::Container)?;
    assert!(state.lock().expect("engine").running);
    Ok(())
}

#[test]
fn docker_health_follows_the_container() -> Test {
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("docker.sock");
    let state = Arc::new(Mutex::new(Engine {
        container: true,
        running: true,
        volume: Some("4".into()),
        ..Engine::default()
    }));
    let _server = support::unix(&socket, engine_script(state.clone()));
    let (_remote, base) = http(Box::new(|_: &Seen| (404, vec![])));
    let mut provider = Docker::connect(
        Id::new(4)?,
        platform(&socket, "orbist-data")?,
        Box::new(Https::new(&base)?),
        vault(&[("docker-token", "container-secret")])?,
    );
    provider.provision(&Plan::free(), &mut Provisioned)?;
    provider.health()?;
    state.lock().expect("engine").running = false;
    assert_eq!(provider.health().unwrap_err(), Reason::Unavailable);
    let context = Context {
        workspace: Id::new(1)?,
        operation: Id::new(1)?,
        authority: 1,
        expected: 0,
        grant: Id::new(1)?,
        deadline: 0,
    };
    assert_eq!(provider.head(&context)?, None);
    Ok(())
}

struct Provisioned;
impl Platform for Provisioned {
    fn ensure(&mut self, _: Destination, binding: Binding) -> Result<Id, Reason> {
        Id::new(binding as u64 + 1)
    }
}
