mod common;

use common::{assert_seen, click, open_settings, seen};
use gpui::TestAppContext;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;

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
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Devices);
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
    let (shell, cx) = open_settings(cx, FixtureWorkspace::managed(), SettingsTab::Devices);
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
