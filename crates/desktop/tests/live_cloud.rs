#![allow(clippy::expect_used)]
#![cfg(unix)]

mod common;

use common::served::Served;
use orbist_desktop::sources::DeviceSource;
use orbist_engine::execution::Programs;
use orbist_protocol::cloud::{Change, SignInChoice};
use orbist_protocol::{LocalReply, LocalRequest};

#[test]
fn skip_is_durable_and_stale_choices_leave_the_live_view_unchanged() {
    let folder = tempfile::tempdir().expect("desktop profile");
    let home = Served::new(folder.path(), Programs::none());
    let initial = home.cloud().expect("local service supports cloud status");
    assert!(!initial.identity.skipped);
    let skip = LocalRequest::SignIn(Change::new(&initial, SignInChoice::Skip));
    assert!(matches!(
        home.cloud_request(skip),
        Ok(LocalReply::Identity(identity)) if identity.skipped
    ));
    let current = home.cloud().expect("updated service view");
    assert!(current.identity.skipped);
    assert_eq!(current.routes, initial.routes);
    assert!(current.identity.issuer.is_none());
    let stale = LocalRequest::SignIn(Change::new(&initial, SignInChoice::Google));
    assert!(home.cloud_request(stale).is_err());
    assert_eq!(home.cloud(), Some(current.clone()));
    drop(home);
    let reopened = Served::new(folder.path(), Programs::none());
    assert_eq!(
        reopened.cloud().expect("saved identity").identity,
        current.identity
    );
}

#[test]
fn live_recovery_uses_only_handles_and_requires_current_local_contents() -> anyhow::Result<()> {
    use orbist_cloud::{Category, Custody, Destination, Id, PrivateKey, Service, Store};
    use orbist_desktop::live::Home;
    use orbist_engine::{
        execution::Scrubber,
        personal_cloud::{Confirmed, Sync},
    };
    use orbist_headless::{CloudRuntime, UnlockedRecovery, testing::Embedded};
    use orbist_protocol::cloud::RestoreRequest;

    let folder = tempfile::tempdir()?;
    let path = folder.path();
    let target = path.join("workspace");
    std::fs::write(&target, b"dirty")?;
    let id = Id::default();
    let local = Destination::default();
    let store = Store::create(&path.join("store"), local, id)?;
    let provider = Service::default();
    let kit = PrivateKey::generate();
    let keys = Custody::new(id, kit.public());
    let mut sync = Sync::new(local, id);
    sync.stage(
        &keys,
        id,
        &[(Category::Preferences, serde_json::json!({"name":"theme"}))],
        &Scrubber::new([])?,
    )?;
    let sealed = sync.pending_bytes().expect("staged copy");
    let copy = Confirmed::verified(keys.pin(), &kit, 1, 20, sealed)?;
    sync.retry(&keys, &provider, &store, 20)?;
    let recovery = UnlockedRecovery::new(keys.pin(), kit, copy, id, target.clone())?;
    let runtime = CloudRuntime {
        recovery: Some(recovery),
        providers: vec![(provider, store)],
        sync: Some((sync, keys, path.join("sync"))),
        ..CloudRuntime::default()
    };
    let _service = Embedded::start_with_cloud(path, Programs::none(), runtime)?;
    let home = Home::connect(path, path)?;
    home.settle();
    let view = home.cloud().expect("cloud status");
    let request = RestoreRequest {
        copy: id,
        proof: view.proof.expect("unlocked proof"),
    };
    let preview = || {
        let result = home.cloud_request(LocalRequest::PreviewRestore(Change::new(
            &view,
            request.clone(),
        )));
        let Ok(LocalReply::RecoveryPreview(copy)) = result else {
            anyhow::bail!("missing preview: {result:?}")
        };
        assert_eq!(copy.confirmed_at, 20);
        Ok(LocalRequest::ConfirmRestore(Change::new(&view, copy.id)))
    };
    let confirm = preview()?;
    assert_eq!(std::fs::read(&target)?, b"dirty");
    std::fs::write(&target, b"edited")?;
    assert!(home.cloud_request(confirm).is_err());
    assert_eq!(std::fs::read(&target)?, b"edited");
    assert_eq!(home.cloud_request(preview()?), Ok(LocalReply::Restored(1)));
    assert_eq!(
        std::fs::read(path.join("workspace.orbist-rollback"))?,
        b"edited"
    );
    assert!(std::fs::read_to_string(&target)?.contains("theme"));
    Ok(())
}

fn provider(issuer: orbist_cloud::Issuer) -> orbist_cloud::HttpOidc {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use orbist_cloud::{Directory, HttpOidc, Https, Issuer, Loopback, MemorySecrets, OidcProvider};
    use serde_json::json;
    use std::{io::Write, net::TcpStream, sync::Arc, time::Duration};
    use tiny_http::{Response, Server};

    let server = Server::http("127.0.0.1:0").expect("fake provider");
    let base = format!("http://{}", server.server_addr());
    let server = Arc::new(server);
    let browser = Loopback::bind(Box::new(move |url| {
        let url = url::Url::parse(url).expect("authorization URL");
        let params = url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        let redirect = url::Url::parse(&params["redirect_uri"]).expect("redirect URI");
        let state = &params["state"];
        let mut socket = TcpStream::connect(redirect.socket_addrs(|| None).expect("loopback")[0])
            .expect("callback");
        write!(
            socket,
            "GET /callback?code=accepted&state={state} HTTP/1.1\r\nHost: localhost\r\n\r\n"
        )
        .expect("authorization response");
        let nonce = params.get("nonce").map(ToString::to_string);
        let email = "ada@example.invalid";
        let claims = json!({"iss":"https://accounts.google.com", "sub":"42",
            "aud":"desktop-client", "nonce":nonce, "exp":u64::MAX, "email":email});
        let jwt = format!(
            "header.{}.signature",
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let responses = match issuer {
            Issuer::GitHub => vec![
                ("/login/oauth/access_token", json!({"access_token":"fake"})),
                ("/user", json!({"id":42,"login":"ada","email":email})),
            ],
            Issuer::Google => vec![("/token", json!({"id_token":jwt}))],
        };
        let server = Arc::clone(&server);
        std::thread::spawn(move || {
            for (path, body) in responses
                .into_iter()
                .chain([("/v1/discovery", json!({"workspaces":[2]}))])
            {
                let request = server
                    .recv_timeout(Duration::from_secs(10))
                    .expect("receive")
                    .expect("request");
                assert_eq!(request.url(), path);
                request
                    .respond(Response::from_string(body.to_string()))
                    .expect("response");
            }
        });
        Ok(())
    }))
    .expect("loopback");
    let secrets = MemorySecrets::default();
    secrets.set("client", "fake").expect("test vault");
    let endpoint = || Box::new(Https::new(&base).expect("provider transport"));
    let provider = match issuer {
        Issuer::GitHub => OidcProvider::github("desktop-client", "client", endpoint(), endpoint()),
        Issuer::Google => OidcProvider::google("desktop-client", "client", endpoint()),
    };
    HttpOidc::new(Box::new(browser), Arc::new(secrets))
        .with(issuer, provider)
        .with_directory(Directory {
            transport: endpoint(),
        })
}

#[gpui::test]
fn first_run_sign_in_discovers_locked_work_without_enrollment(cx: &mut gpui::TestAppContext) {
    sign_in(cx, orbist_cloud::Issuer::GitHub, "ada");
}

#[gpui::test]
fn google_sign_in_shows_verified_identity(cx: &mut gpui::TestAppContext) {
    sign_in(cx, orbist_cloud::Issuer::Google, "ada@example.invalid");
}

fn sign_in(cx: &mut gpui::TestAppContext, issuer: orbist_cloud::Issuer, name: &str) {
    use orbist_desktop::live::{Home, LiveWorkspace};
    use orbist_desktop::pages::SettingsTab;
    use orbist_headless::{CloudRuntime, testing::Embedded};
    use std::rc::Rc;

    let folder = tempfile::tempdir().expect("profile");
    let path = folder.path();
    let runtime = CloudRuntime {
        login: Some(Box::new(provider(issuer))),
        ..CloudRuntime::default()
    };
    let _service = Embedded::start_with_cloud(path, Programs::none(), runtime).expect("home");
    let home = Home::connect(path, path).expect("local socket");
    home.settle();
    let before = home.cloud().expect("cloud view");
    let (shell, cx) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home))));
    common::click(cx, &format!("Continue with {issuer:?}"));
    assert!(!shell.read_with(cx, |shell, _| shell.session().in_first_run()));
    let after = home.cloud().expect("signed in");
    assert_eq!(after.identity.issuer, Some(issuer));
    assert_eq!(after.identity.subject.as_deref(), Some("42"));
    assert_eq!(after.identity.display_name.as_deref(), Some(name));
    assert_eq!(
        after.identity.locked,
        [orbist_cloud::Id::new(2).expect("id")]
    );
    assert_eq!(after.device_names, before.device_names);
    assert_eq!(after.routes, before.routes);
    assert_eq!(after.proof, None);
    assert!(
        home.cloud_request(LocalRequest::CloudStatus(after.identity.locked[0]))
            .is_err()
    );
    for tab in [SettingsTab::Devices, SettingsTab::PersonalCloud] {
        common::show_settings(&shell, cx, tab);
        common::assert_seen(
            cx,
            &[&format!("Orbist account · {issuer:?} · {name}"), "Sign out"],
        );
    }
    common::click(cx, "Sign out");
    let signed_out = home.cloud().expect("signed out").identity;
    assert!(signed_out.skipped);
    assert_eq!(signed_out.issuer, None);
    assert_eq!(signed_out.display_name, None);
    assert_eq!(signed_out.locked, Vec::<orbist_cloud::Id>::new());
}

#[gpui::test]
fn keyboard_opens_the_setup_session_for_the_local_computer(cx: &mut gpui::TestAppContext) {
    use orbist_desktop::{live::LiveWorkspace, pages::SettingsTab};
    use std::rc::Rc;

    let folder = tempfile::tempdir().expect("profile");
    let home = Served::new(folder.path(), Programs::none());
    let (shell, cx) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home))));
    common::press(cx, "escape");
    common::show_settings(&shell, cx, SettingsTab::DeviceHealth(0));
    common::assert_seen(cx, &["Start setup"]);
    common::press(cx, "enter");
    common::assert_seen(cx, &["Open session"]);
    common::press(cx, "enter");
    common::assert_seen(cx, &["Machine setup · This computer"]);
    assert_eq!(home.cloud().expect("view").sessions.len(), 1);
}

fn managed_server(base: &std::path::Path) -> anyhow::Result<tiny_http::Server> {
    use std::{fs, os::unix::fs::PermissionsExt};
    use tiny_http::Server;

    let vault = base.join("managed");
    fs::create_dir_all(&vault)?;
    let server = Server::http("127.0.0.1:0").expect("mock managed");
    let endpoint = format!("http://{}", server.server_addr());
    let key = "ab".repeat(32);
    for (name, value) in [
        ("instance", "1"),
        ("endpoint", &endpoint),
        ("token", "session"),
        ("store-key", &key),
    ] {
        let path = vault.join(name);
        fs::write(&path, value)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(server)
}

#[test]
fn hosted_move_survives_interruption_before_and_after_activation() -> anyhow::Result<()> {
    use orbist_protocol::cloud::{ApprovedPlan, ApprovedPrune, Destination, Phase, ProviderKind};
    use std::{
        fs,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    let folder = tempfile::tempdir()?;
    let base = folder.path().join("home/personal-cloud");
    let server = managed_server(&base)?;
    let managed = Destination {
        kind: ProviderKind::OrbistManaged,
        ..Destination::default()
    };
    let offline = base.join("strict-offline");
    fs::write(&offline, b"")?;
    let home = Served::new(folder.path(), Programs::none());
    let view = home.cloud().expect("status");
    let mut routes = view.routes.clone();
    routes.primary = managed;
    let Ok(LocalReply::CloudPlan(plan)) =
        home.cloud_request(LocalRequest::PlanCloud(Change::new(&view, routes.clone())))
    else {
        anyhow::bail!("missing plan")
    };
    let apply = LocalRequest::ApplyCloud(Change::new(
        &view,
        ApprovedPlan {
            id: plan.id,
            routes,
        },
    ));
    assert!(home.cloud_request(apply.clone()).is_err());
    assert!(server.try_recv()?.is_none());
    fs::remove_file(offline)?;
    let paused = Arc::new(AtomicBool::new(true));
    let _server = mock_store(server, paused.clone());
    assert!(matches!(
        home.cloud_request(apply),
        Ok(LocalReply::Pending(_))
    ));
    home.seed(|_| ());
    drop(home);
    paused.store(false, Ordering::SeqCst);
    let home = Served::new(folder.path(), Programs::none());
    let view = home.cloud().expect("reopened");
    assert_eq!(
        view.migration.as_ref().expect("journal").phase,
        Phase::Preflight
    );
    assert!(
        home.cloud_request(LocalRequest::ResumeMove(Change::new(&view, plan.id)))
            .is_ok()
    );
    for _ in 0..6 {
        home.seed(|_| ());
    }
    assert_eq!(home.cloud().expect("active").routes.primary, managed);
    drop(home);
    let home = Served::new(folder.path(), Programs::none());
    let view = home.cloud().expect("reopened");
    assert_eq!(
        view.migration.as_ref().expect("journal").phase,
        Phase::Active
    );
    assert!(
        home.cloud_request(LocalRequest::CleanupSource(Change::new(
            &view,
            ApprovedPrune {
                id: plan.id,
                source: managed
            }
        )))
        .is_err()
    );
    assert!(
        home.cloud_request(LocalRequest::RollbackMove(Change::new(&view, plan.id)))
            .is_ok()
    );
    for _ in 0..6 {
        home.seed(|_| ());
    }
    assert_eq!(
        home.cloud().expect("returned").routes.primary,
        Destination::default()
    );
    Ok(())
}

fn mock_store(
    server: tiny_http::Server,
    block: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> std::thread::JoinHandle<()> {
    use std::{sync::atomic::Ordering, time::Duration};
    use tiny_http::{Method, Response};

    std::thread::spawn(move || {
        let mut version = 0u64;
        let mut bytes = vec![];
        while let Ok(Some(mut req)) = server.recv_timeout(Duration::from_secs(10)) {
            assert_eq!(req.url(), "/v1/workspaces/1/store");
            assert!(req.headers().iter().any(|h|h.field.equiv("Authorization") && h.value.as_str()=="Bearer session"));
            let (code, body) = if req.method() == &Method::Get {
                if version == 0 {
                    (204, vec![])
                } else {
                    (200, bytes.clone())
                }
            } else if block.load(Ordering::SeqCst) {
                (409, vec![])
            } else {
                let old = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("x-orbist-version"))
                    .expect("CAS")
                    .value
                    .as_str()
                    .parse::<u64>()
                    .expect("version");
                assert_eq!(version, old);
                version += 1;
                bytes = version.to_be_bytes().to_vec();
                req.as_reader()
                    .read_to_end(&mut bytes)
                    .expect("sealed body");
                assert!(!String::from_utf8_lossy(&bytes).contains("workspace"));
                (204, vec![])
            };
            req.respond(Response::from_data(body).with_status_code(code))
                .expect("response");
        }
    })
}
