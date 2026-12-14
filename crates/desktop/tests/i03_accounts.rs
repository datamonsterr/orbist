mod common;

use common::{assert_spoken, open_rows};
use gpui::TestAppContext;
use orbist_desktop::card::fact;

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
