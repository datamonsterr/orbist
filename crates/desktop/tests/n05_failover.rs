mod common;

use common::{assert_spoken, open_rows};
use gpui::TestAppContext;
use orbist_desktop::card::fact;

#[gpui::test]
fn explain_standby_readiness(cx: &mut TestAppContext) {
    let rows = vec![
        fact("Active", "this computer"),
        fact("Last checkpoint", "14:02, event 812"),
        fact("Standby gap", "Studio is 3 events behind"),
        fact("Witness", "build host, voting only"),
        fact("Election", "blocked: only one vote is reachable"),
        fact("Remedy", "wake Studio or the build host"),
    ];
    let (_, cx) = open_rows(cx, "Devices", rows.clone());
    assert_spoken(cx, &rows);
}
