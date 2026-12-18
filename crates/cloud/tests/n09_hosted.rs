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
    migrated: bool,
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
            ("GET", "/accounts/acc123/workers/scripts") => ok(
                &json!([{"id":"orbist-sync-3","migration_tag":state.migrated.then_some("orbist-sqlite-v1")}]),
            ),
            ("PUT", "/accounts/acc123/workers/scripts/orbist-sync-3") => {
                state.migrated |= seen.text().contains("new_sqlite_classes");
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
    let first = platform.ensure(provider.destination(), Binding::SqliteObject)?;
    let mut retry = api(&base, cloudflare_vault()?)?;
    assert_eq!(
        retry.ensure(provider.destination(), Binding::SqliteObject)?,
        first
    );
    let uploads: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .map(|r| r.text())
        .collect();
    assert_eq!(
        uploads
            .iter()
            .filter(|body| body.contains("new_sqlite_classes"))
            .count(),
        1
    );
    assert!(
        uploads
            .last()
            .is_some_and(|body| body.contains("durable_object_namespace"))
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

#[test]
fn sealed_store_round_trip_preserves_every_acknowledged_write() -> Test {
    for kind in [
        ProviderKind::OrbistManaged,
        ProviderKind::Cloudflare,
        ProviderKind::Docker,
    ] {
        let mut version = 0u64;
        let mut record = Vec::new();
        let (_server, base) = http(Box::new(move |request| {
            assert_eq!(request.path, "/v1/workspaces/1/store");
            assert_eq!(request.header("authorization"), Some("Bearer service"));
            match request.method.as_str() {
                "GET" if version == 0 => (204, vec![]),
                "GET" => (200, record.clone()),
                "PUT"
                    if request.header("x-orbist-version") == Some(version.to_string().as_str()) =>
                {
                    assert!(!request.text().contains("receipts"));
                    version += 1;
                    record = version.to_be_bytes().to_vec();
                    record.extend_from_slice(&request.body);
                    (204, vec![])
                }
                _ => (409, vec![]),
            }
        }));
        let dir = tempfile::tempdir()?;
        let keys = vault(&[("token", "service"), ("store-key", &"ab".repeat(32))])?;
        let id = Id::default();
        let open = || -> Result<Store, Reason> {
            let link = Box::new(Https::new(&base)?);
            match kind {
                ProviderKind::OrbistManaged => {
                    OrbistManaged::connect(id, link, keys.clone(), "token").into_store(id)
                }
                ProviderKind::Cloudflare => {
                    Cloudflare::connect(id, link, keys.clone(), "token").into_store(id)
                }
                ProviderKind::Docker => {
                    let engine = DockerEngine::new(
                        Box::new(UnixSocket(dir.path().join("unused"))),
                        keys.clone(),
                        DockerSpec {
                            image: "orbist-store:1".into(),
                            container: "app".into(),
                            volume: "data".into(),
                            host_port: 8787,
                            token: "token".into(),
                        },
                        id,
                    )?;
                    Docker::connect(id, engine, link, keys.clone()).into_store(id)
                }
                ProviderKind::Local => Err(Reason::Invalid),
            }
        };
        let local = Store::create(&dir.path().join("local"), Destination::default(), id)?;
        local.write(1, id, b"before")?;
        let target = open()?;
        let plan = local.plan(&target, Id::new(2)?)?;
        for _ in 0..5 {
            local.advance(&target, &plan, &plan, &Access::default(), &mut Direct)?;
        }
        assert!(local.write(1, Id::new(3)?, b"stale").is_err());
        let reopened = open()?;
        assert_eq!(reopened.read(id)?, b"before");
        reopened.write(2, Id::new(4)?, b"after")?;
        let reverse = reopened.plan(&local, Id::new(5)?)?;
        for _ in 0..5 {
            reopened.advance(&local, &reverse, &reverse, &Access::default(), &mut Direct)?;
        }
        assert_eq!(local.read(id)?, b"before");
        assert_eq!(local.read(Id::new(4)?)?, b"after");
        assert!(reopened.write(2, Id::new(6)?, b"stale").is_err());
    }
    Ok(())
}
