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
    provider_with(issuer, &[2])
}

fn provider_with(issuer: orbist_cloud::Issuer, workspaces: &[u64]) -> orbist_cloud::HttpOidc {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use orbist_cloud::{Directory, HttpOidc, Https, Issuer, Loopback, MemorySecrets, OidcProvider};
    use serde_json::json;
    use std::{io::Write, net::TcpStream, sync::Arc, time::Duration};
    use tiny_http::{Response, Server};

    let server = Server::http("127.0.0.1:0").expect("fake provider");
    let base = format!("http://{}", server.server_addr());
    let server = Arc::new(server);
    let workspaces = workspaces.to_vec();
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
        let workspaces = workspaces.clone();
        std::thread::spawn(move || {
            for (path, body) in responses
                .into_iter()
                .chain([("/v1/discovery", json!({"workspaces": workspaces}))])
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

#[test]
fn trusted_devices_require_a_displayed_challenge_and_confirmed_revocation() -> anyhow::Result<()> {
    use orbist_cloud::{Id, PrivateKey};
    use orbist_desktop::{
        cloud::{Action, State},
        live::Home,
    };
    use orbist_headless::{CloudRuntime, testing::Embedded};
    let folder = tempfile::tempdir()?;
    let path = folder.path();
    let mut runtime = CloudRuntime::open(path)?;
    let id = Id::new(7)?;
    let key = PrivateKey::generate();
    let challenge = runtime
        .offer_device(
            id,
            &serde_json::to_string(&key.public())?,
            "reader",
            "tablet",
            u64::MAX,
        )
        .map_err(anyhow::Error::msg)?;
    let _service = Embedded::start_with_cloud(path, Programs::none(), runtime)?;
    let home = Home::connect(path, path)?;
    home.settle();
    let mut state = State::default();
    let view = home.cloud().expect("trust view");
    assert!(
        view.challenges
            .iter()
            .any(|c| c.id == challenge && c.device == id)
    );
    state.apply(&Action::Approve(id, challenge), home.as_ref());
    state.apply(&Action::Revoke(id), home.as_ref());
    assert!(
        home.cloud()
            .expect("approved")
            .devices
            .iter()
            .any(|d| d.id == id)
    );
    state.apply(&Action::ReviewRevoke(id), home.as_ref());
    state.apply(&Action::Revoke(id), home.as_ref());
    assert!(
        !home
            .cloud()
            .expect("removed")
            .devices
            .iter()
            .any(|d| d.id == id)
    );
    Ok(())
}

fn device_proof(path: &std::path::Path) -> orbist_cloud::PrivateKey {
    let bytes = std::fs::read(path.join("personal-cloud/device.key")).expect("device key");
    orbist_cloud::PrivateKey::from_vault(&bytes).expect("valid device key")
}

fn latest_categories(
    path: &std::path::Path,
    pin: orbist_cloud::Pin,
    revision: u64,
) -> Vec<(orbist_cloud::Category, serde_json::Value)> {
    let store = orbist_cloud::Store::open(
        &path.join("personal-cloud/local.store"),
        orbist_cloud::Destination::default(),
        orbist_cloud::Id::default(),
    )
    .expect("store");
    let (_, bytes) = store.latest_copy().expect("read").expect("copy");
    let proof = device_proof(path);
    serde_json::from_slice(&pin.open(&proof, revision, &bytes).expect("decrypt")).expect("json")
}

#[gpui::test]
fn live_sync_policy_excludes_categories_and_persists_across_restart(cx: &mut gpui::TestAppContext) {
    use orbist_cloud::Category;
    use orbist_desktop::live::{Home, LiveWorkspace};
    use orbist_desktop::pages::SettingsTab;
    use orbist_headless::{CloudRuntime, testing::Embedded};
    use std::rc::Rc;

    let folder = tempfile::tempdir().expect("profile");
    let path = folder.path();
    let runtime = CloudRuntime::open(path).expect("runtime");
    let pin = runtime.sync.as_ref().expect("sync").1.pin();
    let service = Embedded::start_with_cloud(path, Programs::none(), runtime).expect("service");
    let home = Home::connect(path, path).expect("home");
    home.settle();

    {
        let (shell, cx) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home))));
        common::press(cx, "escape");
        common::show_settings(&shell, cx, SettingsTab::PersonalCloud);
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(3600.0)));
        cx.run_until_parked();
        common::assert_seen(
            cx,
            &["Sync policy", "Retention · Keep last 10 verified copies"],
        );

        common::click(cx, "History, on");
        common::click(cx, "Retention: Keep 1");
        common::assert_seen(cx, &["Retention · Keep last 1 verified copies"]);

        let view = home.cloud().expect("updated cloud");
        assert!(view.sync.policy.excluded.contains(&Category::History));
        assert_eq!(view.sync.policy.retention, 1);

        common::click(cx, "Sync now");
        let synced = home.cloud().expect("synced view").sync;
        let (rev, _) = synced.last.expect("confirmed copy");
        let entries = latest_categories(path, pin, rev);
        assert!(!entries.iter().any(|(c, _)| *c == Category::History));

        drop(shell);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    drop(home);
    drop(service);
    cx.run_until_parked();

    let reopened_runtime = CloudRuntime::open(path).expect("reopen runtime");
    let _service2 =
        Embedded::start_with_cloud(path, Programs::none(), reopened_runtime).expect("restarted");
    let home2 = Home::connect(path, path).expect("home2");
    home2.settle();
    let (shell2, cx2) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home2))));
    common::press(cx2, "escape");
    common::show_settings(&shell2, cx2, SettingsTab::PersonalCloud);
    cx2.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(3600.0)));
    cx2.run_until_parked();
    common::assert_seen(
        cx2,
        &["Retention · Keep last 1 verified copies", "History, off"],
    );
}

fn seed_conflict(runtime: &mut orbist_headless::CloudRuntime) -> orbist_cloud::Pin {
    use orbist_cloud::{Category, Custody, Destination, Id, PrivateKey};
    use orbist_engine::{execution::Scrubber, personal_cloud::Sync};
    use serde_json::json;
    orbist_trace::skip!("Seeds conflicting cloud copies");
    let (sync, keys, _) = runtime.sync.as_mut().expect("sync");
    let (provider, store) = &runtime.providers[0];
    let scrub = Scrubber::new([]).expect("scrubber");
    sync.stage(
        keys,
        Id::new(1).expect("id"),
        &[
            (
                Category::Preferences,
                json!({"name": "personal-cloud", "enabled": true}),
            ),
            (
                Category::Policies,
                json!({"name": "sync-retention", "scope": "10", "enabled": true}),
            ),
        ],
        &scrub,
    )
    .expect("stage");
    sync.retry(keys, provider, store, 10).expect("seed rev 1");

    let peer_device = PrivateKey::generate();
    keys.authorize_writer(peer_device.public()).expect("auth");
    let mut peer_keys =
        Custody::from_vault(keys.pin(), &keys.reader_record().expect("rec")).expect("peer custody");
    peer_keys
        .accept_signer(
            &peer_device,
            &keys.signer_grant(peer_device.public()).expect("grant"),
        )
        .expect("accept");
    let mut peer_sync = Sync::new(Destination::default(), keys.pin().workspace);
    let (cid, bytes) = store.latest_copy().expect("latest").expect("bytes");
    peer_sync
        .observe(&peer_keys, (cid, &bytes), 11)
        .expect("observe");
    peer_sync
        .stage(
            &peer_keys,
            Id::new(2).expect("id2"),
            &[
                (
                    Category::Preferences,
                    json!({"name": "personal-cloud", "enabled": true, "theme": "dark"}),
                ),
                (
                    Category::Policies,
                    json!({"name": "sync-retention", "scope": "25", "enabled": true}),
                ),
            ],
            &scrub,
        )
        .expect("peer stage");
    peer_sync
        .retry(&peer_keys, provider, store, 12)
        .expect("peer publish rev 2");
    keys.pin()
}

#[gpui::test]
fn live_conflict_resolution_holds_dependents_and_lands_chosen_side(cx: &mut gpui::TestAppContext) {
    use orbist_cloud::Category;
    use orbist_desktop::live::{Home, LiveWorkspace};
    use orbist_desktop::pages::SettingsTab;
    use orbist_headless::{CloudRuntime, testing::Embedded};
    use std::rc::Rc;

    let folder = tempfile::tempdir().expect("profile");
    let path = folder.path();
    let mut runtime = CloudRuntime::open(path).expect("runtime");
    let pin = seed_conflict(&mut runtime);

    let _service = Embedded::start_with_cloud(path, Programs::none(), runtime).expect("service");
    let home = Home::connect(path, path).expect("home");
    home.settle();
    let (shell, cx) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home))));
    common::press(cx, "escape");
    common::show_settings(&shell, cx, SettingsTab::PersonalCloud);
    cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(3600.0)));
    cx.run_until_parked();

    common::click(cx, "Retention: Keep 5");
    common::click(cx, "Sync now");
    common::assert_seen(
        cx,
        &["Sync conflicts", "Review conflicts", "Sync policy locked"],
    );
    assert!(!common::seen(cx, "Retention: Keep 1"));

    common::click(cx, "Review conflicts");
    common::assert_seen(cx, &["Policies · scope · \"5\" · \"25\""]);
    common::click(cx, "Keep ours (scope)");
    common::click(cx, "Resolve conflicts");
    common::assert_seen(
        cx,
        &[
            "Retention: Keep 1",
            "Retention · Keep last 5 verified copies",
        ],
    );

    let final_rev = home.cloud().expect("resolved").sync.last.expect("copy").0;
    let payload = latest_categories(path, pin, final_rev);
    let prefs = &payload
        .iter()
        .find(|(c, _)| *c == Category::Preferences)
        .expect("prefs")
        .1;
    let pols = &payload
        .iter()
        .find(|(c, _)| *c == Category::Policies)
        .expect("policies")
        .1;
    assert_eq!(prefs["theme"], "dark");
    assert_eq!(pols["scope"], "5");
}

fn assert_offline_restart(cx: &mut gpui::TestAppContext, path: &std::path::Path) {
    use orbist_cloud::NetworkMode;
    use orbist_desktop::live::{Home, LiveWorkspace};
    use orbist_desktop::pages::SettingsTab;
    use orbist_headless::{CloudRuntime, testing::Embedded};
    use std::rc::Rc;
    orbist_trace::skip!("Checks persisted network mode");
    let _service2 = Embedded::start_with_cloud(
        path,
        Programs::none(),
        CloudRuntime::open(path).expect("reopen"),
    )
    .expect("restarted");
    let home2 = Home::connect(path, path).expect("home2");
    home2.settle();
    let (shell2, cx2) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home2))));
    common::press(cx2, "escape");
    common::show_settings(&shell2, cx2, SettingsTab::PersonalCloud);
    cx2.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(3600.0)));
    cx2.run_until_parked();
    common::assert_seen(cx2, &["Network mode · Offline"]);
    assert_eq!(
        home2.cloud().expect("persisted").network,
        NetworkMode::Offline
    );
}

#[gpui::test]
fn live_privacy_and_offline_modes_block_network_and_survive_restart(cx: &mut gpui::TestAppContext) {
    use orbist_cloud::NetworkMode;
    use orbist_desktop::live::{Home, LiveWorkspace};
    use orbist_desktop::pages::SettingsTab;
    use orbist_headless::{CloudRuntime, testing::Embedded};
    use std::rc::Rc;

    let folder = tempfile::tempdir().expect("profile");
    let path = folder.path();
    let runtime = CloudRuntime {
        login: Some(Box::new(provider(orbist_cloud::Issuer::Google))),
        ..CloudRuntime::open(path).expect("runtime")
    };
    let service = Embedded::start_with_cloud(path, Programs::none(), runtime).expect("service");
    let home = Home::connect(path, path).expect("home");
    home.settle();
    {
        let (shell, cx) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home))));
        common::press(cx, "escape");
        common::show_settings(&shell, cx, SettingsTab::PersonalCloud);
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(3600.0)));
        cx.run_until_parked();

        common::click(cx, "Network mode: Privacy");
        common::assert_seen(
            cx,
            &[
                "Direct sync and authorized providers stay active. Orbist services and diagnostics are blocked.",
            ],
        );
        assert_eq!(home.cloud().expect("privacy").network, NetworkMode::Privacy);
        assert!(
            home.cloud_request(
                LocalRequest::SignIn(Change::new(&home.cloud().expect("v"), SignInChoice::Google))
                    .keyed("priv-signin".into()),
            )
            .is_err()
        );

        let mut trace = orbist_trace::subscribe();
        common::click(cx, "Network mode: Offline");
        assert!(
            std::iter::from_fn(|| trace.try_recv().ok())
                .any(|e| e["event"] == "cloud.network_mode" && e["fields"]["mode"] == "offline")
        );
        common::assert_seen(
            cx,
            &[
                "Strict offline mode. Zero outbound traffic, including discovery, providers, push, and diagnostics.",
            ],
        );
        assert_eq!(home.cloud().expect("offline").network, NetworkMode::Offline);
        assert!(
            home.cloud_request(
                LocalRequest::SignIn(Change::new(&home.cloud().expect("v"), SignInChoice::Google))
                    .keyed("off-signin".into()),
            )
            .is_err()
        );
        let mut trace = orbist_trace::subscribe();
        orbist_desktop::sources::IntelligenceSource::account_sign_in(
            home.as_ref(),
            orbist_desktop::sources::SignIn::Start {
                provider: "google".into(),
                device: false,
                replace: None,
            },
        )
        .expect("queued");
        home.settle();

        assert!(
            std::iter::from_fn(|| trace.try_recv().ok())
                .any(|e| e["event"] == "network.blocked" && e["fields"]["surface"] == "sign_in")
        );

        drop(shell);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    drop(home);
    drop(service);
    cx.run_until_parked();

    assert_offline_restart(cx, path);
}

#[gpui::test]
fn offline_mode_shows_stale_quota_readings_on_intelligence_and_usage(
    cx: &mut gpui::TestAppContext,
) {
    use orbist_cloud::NetworkMode;
    use orbist_desktop::live::{Home, LiveWorkspace};
    use orbist_desktop::pages::SettingsTab;
    use orbist_desktop::sources::{IntelligenceSource, UsageSource};
    use orbist_engine::desktop;
    use orbist_engine::execution::{
        Authentication, Harness, Host, Method, Probe, Reading, Scrubber, apply_reading, connect,
    };
    use orbist_headless::{CloudRuntime, testing::Embedded};
    use std::rc::Rc;

    struct StubHost;
    impl Host for StubHost {
        fn probe(&mut self, _harness: Harness) -> Option<Probe> {
            Some(Probe {
                version: "1.0.0".into(),
                methods: vec![Method::Subscription],
            })
        }
        fn authenticate(&mut self, _harness: Harness, _method: Method) -> Authentication {
            Authentication::Identity("Claude-team".into())
        }
    }

    let folder = tempfile::tempdir().expect("profile");
    let path = folder.path();
    let runtime = CloudRuntime::open(path).expect("runtime");
    let service = Embedded::start_with_cloud(path, Programs::none(), runtime).expect("service");
    let now = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_millis(),
    )
    .expect("clock");
    service
        .run(move |engine| {
            let scrubber = Scrubber::new(std::iter::empty()).expect("scrubber");
            let mut journal = desktop::Journal(engine);
            connect(
                &mut journal,
                &mut StubHost,
                &scrubber,
                Harness::Claude,
                Method::Subscription,
            )
            .expect("connect");
            let reading = Reading {
                window: 1,
                remaining: 60,
                limit: Some(100),
                resets_at: Some(now + 3 * 3_600_000),
                window_ms: Some(5 * 3_600_000),
                percentage: true,
            };
            apply_reading(&mut journal, "Claude-team", Ok(Some(reading)), now).expect("reading");
        })
        .expect("seeded");

    let home = Home::connect(path, path).expect("home");
    home.settle();
    let expected_utc = format!(
        "{:02}:{:02}:{:02} UTC",
        now / 3_600_000 % 24,
        now / 60_000 % 60,
        now / 1000 % 60
    );

    let (shell, cx) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home))));
    common::press(cx, "escape");
    common::show_settings(&shell, cx, SettingsTab::PersonalCloud);
    cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(3600.0)));
    cx.run_until_parked();
    common::click(cx, "Network mode: Offline");
    home.settle();
    assert_eq!(home.cloud().expect("offline").network, NetworkMode::Offline);

    let intel = home.intelligence();
    assert!(
        intel
            .accounts
            .iter()
            .any(|account| account.plan.contains("stale")),
        "{:?}",
        intel.accounts
    );
    assert!(intel.as_of.contains(&expected_utc), "{}", intel.as_of);

    let usage = home.usage(7, 0);
    assert_eq!(usage.stale_as_of.as_deref(), Some(expected_utc.as_str()));

    common::show_settings(&shell, cx, SettingsTab::Usage);
    cx.run_until_parked();
    common::assert_seen(cx, &["Readings stale", &format!("as of {expected_utc}")]);

    drop(shell);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
    drop(home);
    drop(service);
}

fn locked_workspace(
    path: &std::path::Path,
    ws: orbist_cloud::Id,
    key: &orbist_cloud::PrivateKey,
    name: &str,
    isolated: bool,
) -> orbist_headless::LockedWorkspace {
    use orbist_cloud::{Category, Custody, Destination, Id};
    use orbist_engine::{execution::Scrubber, personal_cloud::Sync};
    use orbist_headless::LockedWorkspace;
    orbist_trace::skip!("Builds sealed workspace fixtures");
    let custody = Custody::new(ws, key.public());
    let mut sync = Sync::new(Destination::default(), ws);
    sync.stage(
        &custody,
        Id::new(10).expect("op"),
        &[(
            Category::Preferences,
            serde_json::json!({"workspace": name}),
        )],
        &Scrubber::new([]).expect("scrubber"),
    )
    .expect("stage");
    LockedWorkspace {
        pin: custody.pin(),
        revision: 1,
        confirmed_at: 42,
        sealed: sync.pending_bytes().expect("bytes").to_vec(),
        destination: Destination::default().instance,
        restore_path: path.join(format!("restore-{name}")),
        isolated,
    }
}

fn account_key_from_kit(exported: &str) -> orbist_cloud::PrivateKey {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    orbist_trace::skip!("Decodes private test kit");
    let acct_bytes = {
        let encoded = exported.strip_prefix("orbist-kit-v1:").expect("prefix");
        URL_SAFE_NO_PAD.decode(encoded).expect("decode")
    };
    orbist_cloud::PrivateKey::from_vault(&acct_bytes).expect("acct key")
}

#[gpui::test]
fn live_kit_export_and_unlock_keeps_isolated_workspaces_locked(cx: &mut gpui::TestAppContext) {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use orbist_cloud::{Id, Issuer, PrivateKey};
    use orbist_desktop::live::{Home, LiveWorkspace};
    use orbist_desktop::pages::SettingsTab;
    use orbist_headless::{CloudRuntime, testing::Embedded};
    use std::rc::Rc;

    let folder = tempfile::tempdir().expect("profile");
    let path = folder.path();
    let mut runtime = CloudRuntime::open(path).expect("runtime");

    let default_ws = Id::new(2).expect("ws2");
    let isolated_ws = Id::new(3).expect("ws3");

    let iso_key = PrivateKey::generate();
    let iso_kit = format!(
        "orbist-kit-v1:{}",
        URL_SAFE_NO_PAD.encode(iso_key.offline_kit())
    );

    let sealed_acct =
        std::fs::read(path.join("personal-cloud/account-kit.sealed")).expect("sealed");
    assert_ne!(sealed_acct, [] as [u8; 0]);

    runtime.login = Some(Box::new(provider_with(Issuer::Google, &[2, 3])));

    let service = Embedded::start_with_cloud(path, Programs::none(), runtime).expect("service");
    let home = Home::connect(path, path).expect("home");
    home.settle();

    let exported = {
        let (shell, cx) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home))));
        common::click(cx, "Continue with Google");
        common::show_settings(&shell, cx, SettingsTab::PersonalCloud);
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(3600.0)));
        cx.run_until_parked();
        common::assert_seen(
            cx,
            &[
                "Request recovery kit",
                "Locked workspace #2",
                "Locked workspace #3",
            ],
        );

        common::click(cx, "Request recovery kit");
        common::click(cx, "Export recovery kit");
        common::assert_seen(cx, &["Confirm offline storage before exporting your kit."]);
        common::click(cx, "Confirm offline storage, off");
        common::click(cx, "Export recovery kit");
        common::assert_seen(cx, &["Recovery kit exported", "Copy recovery kit"]);
        common::click(cx, "Copy recovery kit");
        let exported = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("copied kit");
        assert!(exported.starts_with("orbist-kit-v1:"));
        common::click(cx, "Done");

        drop(shell);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        exported
    };

    let account_key = account_key_from_kit(&exported);
    let locked_default = locked_workspace(path, default_ws, &account_key, "acct", false);
    let locked_isolated = locked_workspace(path, isolated_ws, &iso_key, "iso", true);
    drop(home);
    drop(service);
    cx.run_until_parked();

    let mut rt2 = CloudRuntime::open(path).expect("rt2");
    rt2.locked_workspaces.insert(default_ws, locked_default);
    rt2.locked_workspaces.insert(isolated_ws, locked_isolated);
    let _service2 = Embedded::start_with_cloud(path, Programs::none(), rt2).expect("svc2");
    let home2 = Home::connect(path, path).expect("home2");
    home2.settle();
    let (shell2, cx2) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home2))));
    common::press(cx2, "escape");
    common::show_settings(&shell2, cx2, SettingsTab::PersonalCloud);
    cx2.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(3600.0)));
    cx2.run_until_parked();

    common::click(cx2, "Enter recovery kit");
    common::type_into(cx2, &exported);
    common::click(cx2, "Unlock account workspaces");
    assert!(!common::seen(cx2, "Locked workspace #2"));
    common::assert_seen(cx2, &["Unlocked workspace #2", "Locked workspace #3"]);

    common::click(cx2, "Select locked workspace #3");
    common::click(cx2, "Enter recovery kit");
    common::type_into(cx2, &iso_kit);
    common::click(cx2, "Unlock selected workspace");
    common::assert_seen(cx2, &["Unlocked workspace #2", "Unlocked workspace #3"]);
    assert!(!common::seen(cx2, "Locked workspace #3"));
}
