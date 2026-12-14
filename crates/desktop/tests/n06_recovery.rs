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
