#![allow(clippy::expect_used)]

mod common;

use common::{assert_seen, click, open_settings, seen};
use gpui::TestAppContext;
use orbist_cloud::{Id, Ledger, Reason, Resource};
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;

fn account(computers: u64, phones: u64) -> Ledger {
    let ledger = Ledger::memory().expect("ledger");
    let workspace = Id::default();
    for (resource, count) in [
        (Resource::Workspaces, 1),
        (Resource::Computers, computers),
        (Resource::Phones, phones),
    ] {
        for n in 1..=count {
            ledger
                .reserve(resource, Id::new(n).expect("id"), workspace)
                .expect("reserve");
        }
    }
    ledger
}

#[gpui::test]
fn review_destination(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Devices);
    assert_seen(cx, &["Personal cloud · Local · No confirmed copy"]);
    click(cx, "Open personal cloud");
    assert_seen(
        cx,
        &[
            "Primary: Local",
            "Primary: Orbist Managed",
            "Primary: Cloudflare",
            "Primary: Docker",
        ],
    );
    click(cx, "Primary: Docker");
    assert_seen(cx, &["Docker volume", "Review destination"]);
    assert!(!seen(cx, "Enable encrypted sync"));
    click(cx, "Primary: Cloudflare");
    assert_seen(
        cx,
        &["Destination · studio.example", "Enable encrypted sync"],
    );
    assert!(!seen(cx, "Docker volume"));
    assert!(!seen(cx, "Cloudflare account"));
    click(cx, "Cancel");
    assert_seen(
        cx,
        &[
            "Primary · Local",
            "Work stays on paired computers. No cloud recovery.",
        ],
    );
    assert!(!seen(cx, "Enable encrypted sync"));
}

#[gpui::test]
fn managed_capacity_and_recovery(cx: &mut TestAppContext) {
    let ledger = account(4, 2);
    assert_eq!(
        ledger.reserve(Resource::Phones, Id::new(3).expect("id"), Id::default()),
        Err(Reason::Full(Resource::Phones))
    );
    let (_, cx) = open_settings(
        cx,
        FixtureWorkspace::with_ledger(&ledger),
        SettingsTab::Devices,
    );
    click(cx, "Open personal cloud");
    click(cx, "Primary: Orbist Managed");
    click(cx, "Continue with GitHub");
    click(cx, "Enable encrypted sync");
    assert_seen(
        cx,
        &[
            "Workspaces · 1 / 3",
            "Computers · 4 / 10",
            "Phones · 2 / 2",
            "Last confirmed copy · #1842 · 14:32",
            "Sync paused · Offline",
        ],
    );
    click(cx, "Show phones");
    assert_seen(cx, &["iPhone", "Pixel"]);
    click(cx, "Retry sync");
    click(cx, "Review recovery");
    assert_seen(
        cx,
        &[
            "Studio · #1842 · 14:32",
            "Restore to · octo-desktop",
            "Unsynced changes will be lost.",
        ],
    );
    click(cx, "Cancel");
    assert!(!seen(cx, "Replace local data"));
    click(cx, "Review recovery");
    click(cx, "Replace local data");
    assert_seen(cx, &["Workspace restored"]);
}

#[gpui::test]
fn full_phone_link_and_stale_recovery(cx: &mut TestAppContext) {
    use orbist_protocol::{LocalRequest, cloud::Change};
    let ledger = account(4, 2);
    let (shell, cx) = open_settings(
        cx,
        FixtureWorkspace::managed_with(&ledger),
        SettingsTab::Devices,
    );
    assert!(!seen(cx, "Add a phone"));
    click(cx, "Phone limit reached");
    click(cx, "Review recovery");
    shell.read_with(cx, |shell, _| {
        let sources = shell.sources();
        if let Some(view) = sources.cloud() {
            assert!(
                sources
                    .cloud_request(LocalRequest::RetrySync(Change::new(
                        &view,
                        view.sync.destination
                    )))
                    .is_ok()
            );
        }
    });
    click(cx, "Replace local data");
    assert!(!seen(cx, "Workspace restored"));
    assert_seen(cx, &["Request unavailable. Check access and try again."]);
}

#[gpui::test]
fn released_slot_reopens_pairing(cx: &mut TestAppContext) {
    let ledger = account(3, 2);
    ledger
        .release(Resource::Phones, Id::new(2).expect("id"), Id::default())
        .expect("release");
    assert_eq!(ledger.usage(Resource::Phones).expect("usage").used, 1);
    let (_, cx) = open_settings(
        cx,
        FixtureWorkspace::managed_with(&ledger),
        SettingsTab::Devices,
    );
    click(cx, "Open personal cloud");
    assert_seen(cx, &["Computers · 3 / 10", "Phones · 1 / 2"]);
    assert!(!seen(cx, "Phone limit reached"));
}

#[gpui::test]
fn selected_provider_explains_setup_before_sign_in(cx: &mut TestAppContext) {
    use orbist_protocol::cloud::{ProviderKind, ProviderSetup};
    let workspace = FixtureWorkspace::sample();
    workspace.set_cloud_setup(
        vec![],
        vec![
            ProviderSetup {
                kind: ProviderKind::OrbistManaged,
                missing: vec!["token".into(), "endpoint".into()],
                problem: None,
            },
            ProviderSetup {
                kind: ProviderKind::Cloudflare,
                missing: vec!["scopes".into()],
                problem: None,
            },
            ProviderSetup {
                kind: ProviderKind::Docker,
                missing: vec![],
                problem: Some(Reason::Invalid),
            },
        ],
    );
    let (_, cx) = open_settings(cx, workspace, SettingsTab::PersonalCloud);
    click(cx, "Primary: Orbist Managed");
    let managed = "Add token, endpoint to personal-cloud/managed/ in the coordinator state directory. Restart Orbist.";
    assert_seen(
        cx,
        &[
            managed,
            "Setup steps",
            "This build has no GitHub or Google sign-in app.",
        ],
    );
    click(cx, "Primary: Cloudflare");
    assert!(!seen(cx, managed));
    assert_seen(
        cx,
        &[
            "Add scopes to personal-cloud/cloudflare/ in the coordinator state directory. Restart Orbist.",
            "SQLite Durable Objects require \"SqliteObject\" in scopes and an empty sqlite-object file.",
            "Setup steps",
        ],
    );
    assert!(!seen(cx, "Enable encrypted sync"));
    click(cx, "Primary: Docker");
    assert_seen(cx, &["Invalid settings", "Setup steps"]);
    assert!(!seen(cx, "Review destination"));
}

#[gpui::test]
fn installed_files_pending_restart(cx: &mut TestAppContext) {
    use orbist_protocol::cloud::{ProviderKind, ProviderSetup};
    let workspace = FixtureWorkspace::sample();
    workspace.set_cloud_setup(
        vec![],
        vec![ProviderSetup {
            kind: ProviderKind::Docker,
            missing: vec![],
            problem: None,
        }],
    );
    let (_, cx) = open_settings(cx, workspace, SettingsTab::PersonalCloud);
    click(cx, "Primary: Docker");
    assert_seen(cx, &["Restart Orbist", "Setup steps"]);
    assert!(!seen(cx, "Review destination"));
}
