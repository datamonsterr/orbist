mod common;

use common::{assert_seen, click, open_cards, open_settings, open_with, press};
use gpui::TestAppContext;
use orbist_desktop::card::{Card, Chip, Hotkey, fact, primary, secondary};
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::model::{StoreRecovery, StoreRecoveryKind};
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn accessible_reset_scope(cx: &mut TestAppContext) {
    let card = Card::new(
        "reset",
        Chip::Attention,
        "Delete all local data?",
        "Settings",
    )
    .lead("This removes tasks, settings and history on this computer. It cannot be undone.")
    .rows(
        "Scope",
        vec![
            fact("Deleted", "tasks, settings, history"),
            fact("Kept", "your project folders"),
            fact("Migration", "failed on the settings file"),
            fact("Secret", "vault TOKEN=abc123"),
        ],
    )
    .action(primary("Retry migration"))
    .action(secondary("Cancel", Hotkey::Escape));
    let (shell, cx) = open_cards(cx, vec![card]);
    assert_seen(
        cx,
        &[
            "Deleted: tasks, settings, history",
            "Secret: vault TOKEN=••••",
            "Retry migration, ⏎",
            "Cancel, Esc",
        ],
    );
    press(cx, "escape");
    assert!(shell.read_with(cx, |shell, _| shell.session().overlay().is_none()));
}

#[gpui::test]
fn secrets_list_names_and_end_access_only(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Secrets);
    assert_seen(
        cx,
        &[
            "Keyring: system keyring · unlocked",
            "STRIPE_TEST_KEY: codex may use it for FM3K-112",
            "DEPLOY_SSH_KEY: not in use",
        ],
    );
    click(cx, "STRIPE_TEST_KEY: End access");
    assert_seen(cx, &["STRIPE_TEST_KEY: not in use"]);
}

#[gpui::test]
fn general_start_over_shows_confirmation_and_cancel_changes_nothing(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::General);
    click(cx, "Delete all local data: Delete");
    assert_seen(
        cx,
        &[
            "Delete all local data?",
            "Scope: engine, attempts, requests, approvals, effects, checkpoints",
            "Kept: your project folders",
            "Confirm delete",
            "Cancel",
        ],
    );
    click(cx, "Cancel");
    click(cx, "Purge task data: Purge");
    assert_seen(
        cx,
        &[
            "Purge task data?",
            "Scope: attempts",
            "Kept: your project folders",
            "Confirm purge",
            "Cancel",
        ],
    );
    click(cx, "Cancel");
}

#[gpui::test]
fn recovery_screen_shows_preserved_store_and_retry_recover(cx: &mut TestAppContext) {
    let workspace = FixtureWorkspace::sample().with_store_recovery(StoreRecovery {
        kind: StoreRecoveryKind::Newer,
        detail: "store schema 3 is newer than the supported schema 2. Open with a compatible Orbist version".into(),
        preserved: "/tmp/orbist.redb".into(),
    });
    let (_, cx) = open_with(cx, std::rc::Rc::new(workspace));
    assert_seen(
        cx,
        &[
            "Saved data is from a newer Orbist",
            "Your original files were left unchanged. Local and remote starts are held until recovery finishes.",
            "Original data: /tmp/orbist.redb",
            "Starts: Local and remote starts held",
            "Retry",
            "Recover",
        ],
    );
    click(cx, "Recover");
    assert_seen(
        cx,
        &[
            "Open this folder with a compatible Orbist build, or restore a known-good backup before retrying.",
        ],
    );
}

#[cfg(unix)]
#[gpui::test]
#[allow(clippy::expect_used)]
fn live_newer_store_shows_recovery_and_holds_work(cx: &mut TestAppContext) {
    use std::path::Path;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use orbist_desktop::live::{Home, LiveWorkspace, service};
    use orbist_desktop::model::Workspace;
    use orbist_store::{MIGRATIONS, Migration, Record, Store};

    #[allow(clippy::unnecessary_wraps)]
    fn future_schema(rows: Vec<Record>) -> Result<Vec<Record>, String> {
        Ok(rows)
    }
    const FUTURE: &[Migration] = &[MIGRATIONS[0], future_schema];

    let dir = tempfile::tempdir().expect("temp dir");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).expect("data dir");
    let store_path = data.join("orbist.redb");
    drop(Store::open_with(&store_path, FUTURE).expect("newer store"));
    let before = std::fs::read(&store_path).expect("original bytes");

    let folder = data.clone();
    let home = Home::supervised(
        &data,
        Box::new(move || {
            let launched = service::launch(
                Path::new(env!("CARGO_BIN_EXE_orbist")),
                &["--headless", "coordinator"],
                &folder,
                &service::nodes(false, false),
                &[],
            )?;
            Ok(service::Found {
                directory: folder.clone(),
                fallback: launched.fallback,
                remote: false,
            })
        }),
    )
    .expect("desktop home");

    let live = Rc::new(LiveWorkspace::new(Rc::clone(&home)));
    let (shell, cx) = open_with(cx, Rc::clone(&live) as Rc<dyn Workspace>);
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        cx.update(|window, cx| shell.update(cx, |shell, cx| shell.tick(window, cx)));
        cx.run_until_parked();
        if common::seen(cx, "Saved data is from a newer Orbist") {
            break;
        }
        assert!(Instant::now() < deadline, "recovery screen never appeared");
        std::thread::sleep(Duration::from_millis(20));
    }

    assert_seen(
        cx,
        &[
            "Saved data is from a newer Orbist",
            "Starts: Local and remote starts held",
            "Retry",
            "Recover",
        ],
    );
    assert!(!live.ask("global", "start work"));
    assert_eq!(std::fs::read(&store_path).expect("unchanged bytes"), before);
}
