mod common;

use common::{assert_seen, assert_spoken, click, open_rows, open_settings, seen};
use gpui::TestAppContext;
use orbist_desktop::card::fact;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::flows::{Enrollment, Pairing, Profile};
use orbist_desktop::pages::SettingsTab;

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

#[gpui::test]
fn enroll_a_computer_from_devices(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Devices);
    assert!(!seen(cx, "Worker: Runs crewmates for chosen projects only"));
    click(cx, "Add a computer: Discover");
    assert_seen(
        cx,
        &[
            "Personal: Your own computer: full access to your projects",
            "Worker: Runs crewmates for chosen projects only",
            "Restricted: No secrets and no network beyond the task",
        ],
    );
    click(cx, "Worker: Choose");
    assert_seen(
        cx,
        &[
            "Pairing: waiting for the other computer",
            "Code expires: in 4m 30s",
        ],
    );
    click(cx, "Pairing: Cancel");
    click(cx, "Restricted: Choose");
    click(cx, "Pairing: Authorize");
    assert_seen(cx, &["Pairing: paired as Restricted"]);
    click(cx, "Pairing: Revoke");
    assert_seen(cx, &["Pairing: access revoked"]);
}
