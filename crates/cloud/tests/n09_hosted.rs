#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod support;

use orbist_cloud::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};
use support::{Seen, http, json as reply};

type Test = Result<(), Box<dyn std::error::Error>>;

fn vault(entries: &[(&str, &str)]) -> Result<Arc<MemorySecrets>, Reason> {
    let vault = MemorySecrets::default();
    for (name, value) in entries {
        vault.set(name, value)?;
    }
    Ok(Arc::new(vault))
}

fn cloudflare_vault() -> Result<Arc<MemorySecrets>, Reason> {
    vault(&[
        ("cf-account", "acc123"),
        ("cf-token", "tok-XYZ"),
        ("cf-sync", "sync-secret"),
    ])
}

fn names() -> CloudflareVault {
    CloudflareVault {
        account: "cf-account".into(),
        token: "cf-token".into(),
        sync_token: "cf-sync".into(),
    }
}

fn ok(result: &Value) -> (u16, Vec<u8>) {
    reply(
        200,
        &json!({"success": true, "errors": [], "result": result}),
    )
}

#[derive(Default)]
struct Account {
    databases: Vec<(String, String)>,
    buckets: BTreeSet<String>,
    r2_enabled: bool,
}

fn cloudflare_api(account: Arc<Mutex<Account>>) -> support::Script {
    Box::new(move |seen: &Seen| {
        let mut state = account.lock().expect("state");
        let path = seen.path.split('?').next().unwrap_or_default().to_owned();
        match (seen.method.as_str(), path.as_str()) {
            ("GET", "/accounts/acc123/d1/database") => ok(&json!(
                state
                    .databases
                    .iter()
                    .map(|(name, uuid)| json!({"name": name, "uuid": uuid}))
                    .collect::<Vec<_>>()
            )),
            ("POST", "/accounts/acc123/d1/database") => {
                let name = seen.json()["name"].as_str().unwrap_or_default().to_owned();
                state.databases.push((name.clone(), "db-uuid-1".into()));
                ok(&json!({"name": name, "uuid": "db-uuid-1"}))
            }
            ("PUT", "/accounts/acc123/workers/scripts/orbist-sync-3") => {
                ok(&json!({"id": "orbist-sync-3"}))
            }
            ("POST", "/accounts/acc123/workers/scripts/orbist-sync-3/subdomain") => {
                ok(&json!({"enabled": true}))
            }
            ("GET", "/accounts/acc123/workers/subdomain") => ok(&json!({"subdomain": "me"})),
            ("GET", p) if p.starts_with("/accounts/acc123/r2/buckets/") => {
                let name = p.rsplit('/').next().unwrap_or_default();
                if !state.r2_enabled {
                    reply(
                        403,
                        &json!({"success": false, "errors": [{"code": 10042}], "result": null}),
                    )
                } else if state.buckets.contains(name) {
                    ok(&json!({"name": name}))
                } else {
                    reply(
                        404,
                        &json!({"success": false, "errors": [{"code": 10006}], "result": null}),
                    )
                }
            }
            ("POST", "/accounts/acc123/r2/buckets") => {
                let name = seen.json()["name"].as_str().unwrap_or_default().to_owned();
                state.buckets.insert(name.clone());
                ok(&json!({"name": name}))
            }
            _ => (404, vec![]),
        }
    })
}

fn api(base: &str, secrets: Arc<MemorySecrets>) -> Result<CloudflareApi, Reason> {
    Ok(CloudflareApi::new(
        Box::new(Https::new(base)?),
        secrets,
        names(),
        Id::new(3)?,
    ))
}

#[test]
fn cloudflare_provisions_worker_and_d1_through_rest() -> Test {
    let account = Arc::new(Mutex::new(Account::default()));
    let (server, base) = http(cloudflare_api(account.clone()));
    let mut platform = api(&base, cloudflare_vault()?)?;
    let mut provider = Cloudflare::new(Id::new(3)?);
    provider.provision(&Plan::free(), &mut platform)?;
    provider.health()?;

    let seen = server.requests();
    let calls: Vec<_> = seen
        .iter()
        .map(|s| format!("{} {}", s.method, s.path))
        .collect();
    assert_eq!(
        calls,
        [
            "GET /accounts/acc123/d1/database?name=orbist-sync-3",
            "POST /accounts/acc123/d1/database",
            "PUT /accounts/acc123/workers/scripts/orbist-sync-3",
            "POST /accounts/acc123/workers/scripts/orbist-sync-3/subdomain",
            "GET /accounts/acc123/workers/subdomain",
        ]
    );
    for request in &seen {
        assert_eq!(request.header("authorization"), Some("Bearer tok-XYZ"));
        assert!(!request.path.contains("tok-XYZ"));
    }
    assert_eq!(seen[1].json(), json!({"name": "orbist-sync-3"}));
    assert_eq!(seen[3].json(), json!({"enabled": true}));
    let upload = &seen[2];
    let content = upload.header("content-type").unwrap_or_default().to_owned();
    assert!(content.starts_with("multipart/form-data; boundary=orbist"));
    let body = upload.text();
    assert!(body.contains("name=\"metadata\""));
    assert!(body.contains("\"main_module\":\"worker.mjs\""));
    assert!(body.contains("\"type\":\"d1\""));
    assert!(body.contains("\"id\":\"db-uuid-1\""));
    assert!(body.contains("\"name\":\"SYNC_TOKEN\""));
    assert!(body.contains("sync-secret"));
    assert!(body.contains("application/javascript+module"));
    assert!(body.contains(WORKER));
    assert!(!body.contains("tok-XYZ"));
    assert!(!body.contains("r2_bucket"));
    assert_eq!(
        platform.worker_url(),
        Some("https://orbist-sync-3.me.workers.dev")
    );
    Ok(())
}

#[test]
fn cloudflare_retry_reuses_database_and_selects_r2() -> Test {
    let account = Arc::new(Mutex::new(Account {
        databases: vec![("orbist-sync-3".into(), "db-uuid-1".into())],
        r2_enabled: true,
        ..Account::default()
    }));
    let (server, base) = http(cloudflare_api(account.clone()));
    let mut platform = api(&base, cloudflare_vault()?)?;
    let mut provider = Cloudflare::new(Id::new(3)?);
    let plan = ApprovedPlan {
        workspace: Id::new(1)?,
        consent: Id::new(2)?,
        selected: vec![Binding::R2],
    }
    .plan();
    provider.provision(&plan, &mut platform)?;
    let seen = server.requests();
    assert!(
        !seen
            .iter()
            .any(|s| s.method == "POST" && s.path.ends_with("/d1/database"))
    );
    let uploads: Vec<_> = seen.iter().filter(|s| s.method == "PUT").collect();
    assert_eq!(uploads.len(), 2);
    assert!(!uploads[0].text().contains("r2_bucket"));
    assert!(uploads[1].text().contains("\"type\":\"r2_bucket\""));
    assert!(
        uploads[1]
            .text()
            .contains("\"bucket_name\":\"orbist-sync-3\"")
    );
    assert!(
        seen.iter()
            .any(|s| s.method == "POST" && s.path == "/accounts/acc123/r2/buckets")
    );
    assert_eq!(account.lock().expect("state").buckets.len(), 1);
    Ok(())
}

#[test]
fn cloudflare_refusals_stay_visible() -> Test {
    let account = Arc::new(Mutex::new(Account::default()));
    let (server, base) = http(cloudflare_api(account));
    let mut platform = api(&base, cloudflare_vault()?)?;
    let mut provider = Cloudflare::new(Id::new(3)?);
    let plan = ApprovedPlan {
        workspace: Id::new(1)?,
        consent: Id::new(2)?,
        selected: vec![Binding::R2],
    }
    .plan();
    assert_eq!(
        provider.provision(&plan, &mut platform).unwrap_err(),
        Reason::Paid
    );
    assert_eq!(
        platform
            .ensure(provider.destination(), Binding::SqliteObject)
            .unwrap_err(),
        Reason::Unsupported
    );
    let before = server.requests().len();
    let mut missing = api(&base, vault(&[("cf-account", "acc123")])?)?;
    assert_eq!(
        missing
            .ensure(provider.destination(), Binding::D1)
            .unwrap_err(),
        Reason::Denied
    );
    let mut wrong_account = api(
        &base,
        vault(&[("cf-account", "../etc"), ("cf-token", "t")])?,
    )?;
    assert_eq!(
        wrong_account
            .ensure(provider.destination(), Binding::D1)
            .unwrap_err(),
        Reason::Invalid
    );
    assert_eq!(server.requests().len(), before);
    let mut elsewhere = api(&base, cloudflare_vault()?)?;
    assert_eq!(
        elsewhere
            .ensure(
                Destination {
                    kind: ProviderKind::Docker,
                    instance: Id::default()
                },
                Binding::D1
            )
            .unwrap_err(),
        Reason::Unsupported
    );
    Ok(())
}

#[test]
fn cloudflare_worker_data_plane_uses_the_sync_token() -> Test {
    let (server, base) = http(Box::new(|seen: &Seen| match seen.path.as_str() {
        "/v1/workspaces/1/head" => reply(
            200,
            &json!({"revision": 3, "manifest": hex(&[2; 32]), "confirmed_at": 9}),
        ),
        _ => (404, vec![]),
    }));
    let worker = Cloudflare::connect(
        Id::new(3)?,
        Box::new(Https::new(&base)?),
        cloudflare_vault()?,
        "cf-sync",
    );
    let context = Context {
        workspace: Id::new(1)?,
        operation: Id::new(4)?,
        authority: 1,
        expected: 0,
        grant: Id::new(5)?,
        deadline: 0,
    };
    let copy = worker.head(&context)?.expect("copy");
    assert_eq!((copy.revision, copy.manifest), (3, [2; 32]));
    assert_eq!(copy.destination.kind, ProviderKind::Cloudflare);
    assert_eq!(
        server.requests()[0].header("authorization"),
        Some("Bearer sync-secret")
    );
    assert_eq!(
        Cloudflare::new(Id::new(3)?).head(&context).unwrap_err(),
        Reason::Unavailable
    );
    Ok(())
}

#[cfg(unix)]
mod docker {
    use super::*;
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
}
