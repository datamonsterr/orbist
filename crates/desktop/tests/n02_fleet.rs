mod common;
use common::{assert_seen, click, open_settings, seen, show_settings};
use gpui::TestAppContext;
use orbist_desktop::{
    fixture::FixtureWorkspace,
    fixture_settings::FixtureSettings,
    pages::{Intent, PageState, SettingsTab, apply},
    sources::DeviceSource,
};
use orbist_protocol::fleet::{Action, Participation, Placement, Proposal};

#[gpui::test]
fn settings_follow_the_project_and_worker(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Models);
    click(cx, "Learn personal preferences, off");
    show_settings(&shell, cx, SettingsTab::ProjectPage(1));
    click(cx, "Maintain living spec, on");
    click(cx, "Runs on: studio-mac");
    show_settings(&shell, cx, SettingsTab::ProjectPage(0));
    assert_seen(cx, &["Maintain living spec, on", "This computer"]);
    assert!(!seen(cx, "Runs on: studio-mac"));
    show_settings(&shell, cx, SettingsTab::Devices);
    click(cx, "studio-mac: Paused");
    click(cx, "studio-mac: Preview retirement");
    click(cx, "studio-mac: Cancel");
    assert!(!seen(cx, "studio-mac: Confirm retirement"));
    show_settings(&shell, cx, SettingsTab::ProjectPage(1));
    assert_seen(
        cx,
        &[
            "Maintain living spec, off",
            "Runs on: Auto",
            "Runs on: This computer",
            "studio-mac · Paused",
        ],
    );
    assert!(!seen(cx, "Runs on: studio-mac"));
    show_settings(&shell, cx, SettingsTab::Models);
    assert_seen(cx, &["Learn personal preferences, on"]);
}

#[test]
fn refuses_unapproved_stale_and_paused_placements() -> Result<(), String> {
    let settings = FixtureSettings::default();
    let worker = settings.fleet().workers[0].id.clone();
    let place = |project| Action::Place {
        project,
        placement: Placement::Worker(worker.clone()),
    };
    let mut page = PageState::default();
    for id in [1, 3] {
        apply(&Intent::Fleet(place(id)), &settings, &mut page);
        assert!(page.settings_error.is_some());
    }
    settings.fleet_action(&Action::Participate {
        worker: worker.clone(),
        mode: Participation::ExplicitOnly,
    })?;
    apply(&Intent::Fleet(place(2)), &settings, &mut page);
    assert!(page.settings_error.is_none());
    assert_eq!(
        settings.fleet().projects[1].placement,
        Placement::Worker(worker.clone())
    );
    settings.fleet_action(&Action::Participate {
        worker: worker.clone(),
        mode: Participation::Paused,
    })?;
    assert!(settings.fleet_action(&place(2)).is_err());
    settings.fleet_action(&Action::Participate {
        worker: worker.clone(),
        mode: Participation::Automatic,
    })?;
    settings.fleet.borrow_mut().workers[0].observed_ms = 1;
    assert!(settings.fleet_action(&place(2)).is_err());
    assert!(settings.fleet_action(&Action::Retire { worker }).is_err());
    Ok(())
}

#[gpui::test]
fn review_host_and_retire(cx: &mut TestAppContext) {
    let workspace = FixtureWorkspace::every_state();
    workspace
        .settings_data
        .fleet
        .borrow_mut()
        .proposals
        .push(Proposal {
            id: "abc".into(),
            title: "build host".into(),
            detail: "fingerprint abc".into(),
            blocked: false,
            action: Action::ReviewHost {
                id: "abc".into(),
                allow: true,
            },
        });
    let (_, cx) = open_settings(cx, workspace, SettingsTab::Devices);
    click(cx, "build host: Approve");
    assert!(!seen(cx, "build host: Approve"));
    click(cx, "studio-mac: Preview retirement");
    assert_seen(
        cx,
        &[
            "studio-mac: Confirm retirement",
            "studio-mac: Abort retirement",
            "studio-mac: Emergency revoke",
        ],
    );
    click(cx, "studio-mac: Abort retirement");
    assert!(!seen(cx, "studio-mac: Confirm retirement"));
    click(cx, "studio-mac: Preview retirement");
    click(cx, "studio-mac: Confirm retirement");
    assert!(!seen(cx, "studio-mac: Preview retirement"));
}

#[gpui::test]
fn preview_move_and_request_subtree_stop(cx: &mut TestAppContext) {
    use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
    use orbist_protocol::{NodeKey, fleet::Attempt};
    let workspace = FixtureWorkspace::every_state();
    workspace
        .settings_data
        .fleet
        .borrow_mut()
        .attempts
        .push(Attempt {
            id: AttemptRef {
                task_id: TaskId("T1".into()),
                attempt_id: AttemptId("2".into()),
            },
            project: 2,
            active: true,
            movable: true,
            worker: NodeKey("desktop".into()),
            state: "Running".into(),
            reason: "Pinned".into(),
            started: None,
            origin: "Here".into(),
            pending_children: 1,
        });
    let (_, cx) = open_settings(cx, workspace, SettingsTab::Devices);
    assert_seen(
        cx,
        &[
            "T1 · 2 · Running · Here · desktop · Pinned · Start details · Unknown · Pending subtasks · 1",
            "T1 · 2 · Running: Stop this task",
        ],
    );
    click(cx, "T1 · 2 · Running: Preview move to studio-mac");
    assert_seen(cx, &["T1: Confirm move"]);
    click(cx, "T1 · 2 · Running: Stop with subtasks");
    assert!(!seen(cx, "T1: Confirm move"));
    assert_seen(
        cx,
        &[
            "T1 · 2 · Stop requested · Here · desktop · Pinned · Start details · Unknown · Pending subtasks · 1",
        ],
    );
}
