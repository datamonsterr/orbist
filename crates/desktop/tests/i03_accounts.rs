mod common;

use common::{assert_seen, assert_spoken, click, open_rows, open_settings, show_settings};
use gpui::TestAppContext;
use orbist_desktop::card::fact;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn explain_waiting_route(cx: &mut TestAppContext) {
    let rows = vec![
        fact("Route", "claude-opus on the work account"),
        fact("Skipped", "personal account: policy forbids this project"),
        fact("Allowance", "about 40% left, estimated"),
        fact("Waiting", "because the work account resets in 2h 10m"),
        fact("Cost of this task", "$1.84, 88k tokens"),
        fact("Today", "$6.20 across 4 tasks"),
    ];
    let (_, cx) = open_rows(cx, "Why this task waits", rows.clone());
    assert_spoken(cx, &rows);
}

#[gpui::test]
fn models_and_usage_explain_routes_and_cost(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Routing);
    assert_seen(
        cx,
        &[
            "Chosen: claude-sonnet-5-5 on the work account",
            "Skipped: personal account: policy forbids this project",
            "Waiting: the work account resets in 2h 10m",
            "Allowance: about 40% left, estimated",
        ],
    );
    show_settings(&shell, cx, SettingsTab::Models);
    assert_seen(cx, &["low: gpt-5.5-mini first, then claude-haiku-5-5"]);
    show_settings(&shell, cx, SettingsTab::Routing);
    click(cx, "Routing mode: Preview");
    let mode = shell.read_with(cx, |shell, _| shell.sources().models().routing_mode);
    assert_eq!(mode, 1);
    show_settings(&shell, cx, SettingsTab::Usage);
    click(cx, "Show usage as: Cost");
    assert_seen(
        cx,
        &[
            "Spent: $42.10, estimated in 30 days",
            "Fit routing on one row: $1.84, estimated",
        ],
    );
    click(cx, "Period: 7 days");
    assert_seen(cx, &["Spent: $42.10, estimated in 7 days"]);
}

#[gpui::test]
fn claude_chip_opens_sign_in_without_prefilling_the_composer(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Intelligence);
    click(cx, "Add account: Claude");
    assert_seen(cx, &["Claude", "Starting…", "Tab: Accounts"]);
    assert_eq!(
        shell.read_with(cx, orbist_desktop::ui::Shell::composer_text),
        ""
    );
}

#[gpui::test]
fn submit_and_dismiss_a_sign_in_code(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Intelligence);
    click(cx, "Add account: Claude");
    click(cx, "Refresh");
    assert_seen(cx, &["Claude · claude-1", "Waiting for sign-in…", "Cancel"]);
    click(cx, "Sign-in code");
    common::type_into(cx, "sample-code");
    click(cx, "Submit");
    assert_seen(cx, &["Signed in", "Done"]);
    click(cx, "Done");
    assert!(!common::seen(cx, "Signed in"));
}

#[gpui::test]
fn a_waiting_claude_sign_in_without_a_link_says_why_and_shows_the_recovery_command(
    cx: &mut TestAppContext,
) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Intelligence);
    click(cx, "Add account: Claude");
    click(cx, "Refresh");
    assert_seen(
        cx,
        &[
            "The CLI did not print a usable sign-in link. Run the recovery command in a terminal, or enter the code if it asks for one.",
            "Recovery command",
            "Copy Recovery command",
        ],
    );
    assert!(!common::seen(cx, "Open in browser"));
}

#[gpui::test]
fn codex_starts_with_device_code_and_can_cancel(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Intelligence);
    click(cx, "Add account: Codex");
    assert_eq!(
        shell.read_with(cx, orbist_desktop::ui::Shell::composer_text),
        ""
    );
    click(cx, "Refresh");
    assert_seen(
        cx,
        &[
            "Device code",
            "Copy Device code",
            "Open in browser",
            "Copy link",
        ],
    );
    click(cx, "Cancel");
    assert!(!common::seen(cx, "Device code"));
}

#[cfg(unix)]
#[gpui::test]
#[allow(clippy::expect_used)]
fn intelligence_projects_a_bound_key_without_its_credential(cx: &mut TestAppContext) {
    use orbist_desktop::{live::LiveWorkspace, sources::IntelligenceSource};
    use orbist_engine::{
        desktop,
        execution::{Lease, Programs, store_lease},
    };
    use orbist_store::{Change, Record, Scope};
    use std::rc::Rc;

    let folder = tempfile::tempdir().expect("temporary home");
    let home = common::served::Served::new(folder.path(), Programs::none());
    let machine=home.seed(|coordinator|{
        let holder=coordinator.identity().device_name.clone();
        coordinator.commit_with(None,&[Change::Put(Record{
            scope: Scope::Engine,key:"sign-in/1/key".into(),updated_at:1,
            value:serde_json::json!({"harness":"Codex","method":"Key","identity":"sk-private-account","version":""}),
        })]).expect("legacy sign-in");
        store_lease(&mut desktop::Journal(coordinator),&Lease{account:"sk-private-account".into(),holder:holder.clone(),epoch:1,bound:true,refreshing:false}).expect("bind");
        holder
    });
    let board = home.intelligence();
    let account = &board.accounts[0];
    assert_eq!(account.holder.as_ref(), Some(&machine));
    assert_eq!(account.machines, [machine.as_str()]);
    assert!(!format!("{board:?}").contains("sk-private-account"));
    let (shell, cx) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home))));
    common::press(cx, "enter");
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(2400.)));
    show_settings(&shell, cx, SettingsTab::Intelligence);
    assert_seen(
        cx,
        &[&format!(
            "Key · CLI unknown · Held by {machine} · Use on {machine}"
        )],
    );
}
