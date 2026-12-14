mod common;

use common::{assert_spoken, open_rows};
use gpui::TestAppContext;
use orbist_desktop::card::fact;
use orbist_desktop::flows::{Enrollment, Pairing, Profile};

#[gpui::test]
fn guide_discovery(cx: &mut TestAppContext) {
    let mut enrollment = Enrollment::default();
    enrollment.authorize();
    assert_eq!(enrollment.state, Pairing::Discovered, "no implicit pairing");
    enrollment.request(Profile::Worker);
    enrollment.cancel();
    assert_eq!(
        (enrollment.state, enrollment.chosen),
        (Pairing::Discovered, None)
    );
    enrollment.request(Profile::Restricted);
    enrollment.authorize();
    assert_eq!(enrollment.state, Pairing::Paired);
    enrollment.revoke();
    assert_eq!(enrollment.state, Pairing::Revoked);
    let mut rows: Vec<_> = Profile::ALL
        .into_iter()
        .map(|profile| {
            let (name, text) = profile.explain();
            fact(name, text)
        })
        .collect();
    rows.push(fact("Pairing", "waiting for the other computer"));
    rows.push(fact("Code expires", "in 4m 30s"));
    rows.push(fact("Revoke", "any time in Devices"));
    let (_, cx) = open_rows(cx, "A computer nearby", rows.clone());
    assert_spoken(cx, &rows);
}
