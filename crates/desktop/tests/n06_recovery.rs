mod common;

use common::{assert_seen, open_rows};
use gpui::TestAppContext;
use orbist_desktop::card::fact;

#[gpui::test]
fn accessible_checkpoint_gap(cx: &mut TestAppContext) {
    let rows = vec![
        fact("Last confirmed", "step 3 of 6 at 14:02"),
        fact("Missing", "the result of the publish step"),
        fact("Held", "publish waits for you to check it"),
        fact("Provider", "PROVIDER_TOKEN=abc123"),
    ];
    let (_, cx) = open_rows(cx, "Recovery record", rows);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    assert_seen(
        cx,
        &[
            "Last confirmed: step 3 of 6 at 14:02",
            "Missing: the result of the publish step",
            "Held: publish waits for you to check it",
            "Provider: PROVIDER_TOKEN=••••",
        ],
    );
}

#[gpui::test]
#[allow(clippy::expect_used)]
fn service_without_recovery(cx: &mut TestAppContext) {
    let run: orbist_protocol::RunView = serde_json::from_value(serde_json::json!({
        "task": "ORB-26", "status": "working", "detail": "", "account": "",
        "provider": "codex", "started": 1, "ended": 0, "tools": 0,
        "tool_limit": 8, "tools_held": false
    }))
    .expect("a run sent before recovery records");
    let mut workspace = orbist_desktop::fixture::FixtureWorkspace::every_state();
    workspace.recovery = run.recovery;
    let (shell, cx) = common::open(cx, workspace);
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.show_stage(orbist_desktop::session::Stage::Record(run.task), window, cx);
        });
    });
    cx.run_until_parked();
    assert_seen(cx, &["Model: Codex"]);
    assert!(!common::seen(cx, "Missed targets: 0"));
    assert!(!common::seen(cx, "Capture lag: 0 ms"));
}
