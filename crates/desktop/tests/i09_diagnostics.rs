mod common;

use common::{assert_seen, open_rows};
use gpui::TestAppContext;
use orbist_desktop::card::fact;
use orbist_desktop::flows::{Build, Observe, observe_available};

#[test]
fn restrict_observe_builds() {
    assert!(observe_available(Build::Development, true));
    assert!(observe_available(Build::Alpha, true));
    assert!(!observe_available(Build::Normal, true));
    assert!(!observe_available(Build::Development, false));
}

#[gpui::test]
fn inspect_observe_session(cx: &mut TestAppContext) {
    let mut observe = Observe::default();
    observe.switch("FM3K-118", 1);
    assert!(observe.apply("FM3K-118", 1, "building"));
    observe.switch("FM3K-120", 2);
    assert!(!observe.apply("FM3K-118", 9, "stale"));
    assert!(observe.apply("FM3K-120", 1, "testing"));
    assert!(!observe.apply("FM3K-120", 1, "duplicate"));
    observe.paused = true;
    assert!(!observe.apply("FM3K-120", 2, "later"));
    assert_eq!(
        (observe.list_selection, observe.detail.as_slice()),
        (2, &["testing".to_owned()][..])
    );
    let rows = vec![fact("Session", &observe.status())];
    let (_, cx) = open_rows(cx, "Observe", rows);
    assert_seen(cx, &["Session: Watching FM3K-120, paused"]);
}
