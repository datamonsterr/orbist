use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::session::{Focus, Overlay, Session};

fn session() -> (FixtureWorkspace, Session) {
    let workspace = FixtureWorkspace::sample();
    let session = Session::new(&workspace);
    (workspace, session)
}

#[test]
fn starts_on_the_first_project_with_the_composer_focused() {
    let (_, session) = session();
    assert_eq!(session.active(), "orbist");
    assert_eq!(session.focus(), &Focus::Composer);
    assert_eq!(session.overlay(), None);
}

#[test]
fn dismissing_an_overlay_restores_focus() {
    let (workspace, mut session) = session();
    session.select_crew(&workspace, 1);
    let before = session.focus().clone();
    assert!(matches!(before, Focus::Crew(_)));
    for overlay in [Overlay::Cards, Overlay::Search, Overlay::Settings] {
        session.open(overlay.clone());
        assert_eq!(session.focus(), &Focus::Overlay);
        session.dismiss();
        assert_eq!(session.overlay(), None);
        assert_eq!(session.focus(), &before);
    }
}

#[test]
fn replacing_one_overlay_with_another_keeps_the_original_return_focus() {
    let (_, mut session) = session();
    session.open(Overlay::Search);
    session.open(Overlay::Settings);
    session.dismiss();
    assert_eq!(session.focus(), &Focus::Composer);
}

#[test]
fn dismiss_without_overlay_returns_to_the_composer() {
    let (workspace, mut session) = session();
    session.select_crew(&workspace, 1);
    session.dismiss();
    assert_eq!(session.focus(), &Focus::Composer);
}

#[test]
fn crew_selection_wraps_both_ways_and_opens_detail() {
    let (workspace, mut session) = session();
    session.select_crew(&workspace, 1);
    assert_eq!(session.focus(), &Focus::Crew("ORB-24".to_owned()));
    session.select_crew(&workspace, -1);
    assert_eq!(session.focus(), &Focus::Crew("ORB-22".to_owned()));
    session.open_selected_detail();
    assert_eq!(
        session.overlay(),
        Some(&Overlay::TaskDetail("ORB-22".to_owned()))
    );
    session.dismiss();
    assert_eq!(session.focus(), &Focus::Crew("ORB-22".to_owned()));
}

#[test]
fn switching_follows_most_recent_use() {
    let (_, mut session) = session();
    session.switch_recent();
    session.end_switch();
    assert_eq!(session.active(), "global");
    session.switch_recent();
    session.end_switch();
    assert_eq!(session.active(), "orbist");
    session.switch_recent();
    session.switch_recent();
    session.end_switch();
    assert_eq!(session.active(), "fieldnotes");
    assert_eq!(session.recent(), ["fieldnotes", "orbist", "global"]);
}

#[test]
fn holding_the_modifier_walks_all_recent_first_mates_and_wraps() {
    let (_, mut session) = session();
    let mut visited = Vec::new();
    for _ in 0..3 {
        session.switch_recent();
        visited.push(session.active().to_owned());
    }
    assert_eq!(visited, ["global", "fieldnotes", "orbist"]);
}

#[test]
fn each_first_mate_keeps_its_draft_and_focus() {
    let (workspace, mut session) = session();
    session.set_draft("pair the studio".to_owned());
    session.select_crew(&workspace, 1);
    session.activate("fieldnotes");
    assert_eq!(session.draft(), "");
    assert_eq!(session.focus(), &Focus::Composer);
    session.activate("orbist");
    assert_eq!(session.draft(), "pair the studio");
    assert_eq!(session.focus(), &Focus::Crew("ORB-24".to_owned()));
}

#[test]
fn switching_closes_an_overlay_and_unknown_ids_are_ignored() {
    let (_, mut session) = session();
    session.open(Overlay::Search);
    session.activate("global");
    assert_eq!(session.overlay(), None);
    session.activate("nowhere");
    assert_eq!(session.active(), "global");
}

#[test]
fn first_run_moves_between_three_choices() {
    let workspace = FixtureWorkspace::first_run();
    let mut session = Session::new(&workspace);
    assert!(session.in_first_run());
    assert_eq!(session.first_run_choice(), 0);
    session.move_first_run_choice(-1);
    assert_eq!(session.first_run_choice(), 2);
    session.move_first_run_choice(1);
    assert_eq!(session.first_run_choice(), 0);
    session.finish_first_run();
    assert!(!session.in_first_run());
}
