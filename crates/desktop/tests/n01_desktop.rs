mod common;

use std::rc::Rc;

use common::{
    assert_seen, composer_focused, keycap, open, open_cards, overlay, press, primary_key, seen,
    type_into,
};
use gpui::TestAppContext;
use orbist_desktop::card::{Figure, Tone};
use orbist_desktop::cases;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::flows::{Capability, Event, Inbox, Sandbox, Scale};
use orbist_desktop::layout::orbit;
use orbist_desktop::model::{CrewState, PodSize, RingStyle, Workspace};
use orbist_desktop::motion;
use orbist_desktop::records::TaskRecord;
use orbist_desktop::session::{Focus, Overlay};
use orbist_desktop::theme;

#[gpui::test]
fn render_native_rest(cx: &mut TestAppContext) {
    let (_, cx) = open(cx, FixtureWorkspace::every_state());
    let switch = "Global first mate, Ctrl+Tab";
    let search = format!("Search, {}", keycap("k"));
    let board = format!("Task board, {}", keycap("b"));
    let settings = format!("Settings, {}", keycap(","));
    assert_seen(
        cx,
        &[
            switch,
            "Orbist first mate, Ctrl+Tab",
            "Add project",
            &search,
            &board,
            &settings,
            "Activity",
            "Claude quota 62% used",
            "Branch main",
            "Computer this computer",
        ],
    );
}

#[gpui::test]
fn restore_modal_focus(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::every_state());
    press(cx, "alt-right");
    let invoker = Focus::Crew("ORB-24".to_owned());
    let focus = |cx: &mut gpui::VisualTestContext| {
        shell.read_with(cx, |shell, _| shell.session().focus().clone())
    };
    assert_eq!(focus(cx), invoker);
    for keys in ["j", "k", ","] {
        press(cx, &primary_key(keys));
        press(cx, "escape");
        assert_eq!(focus(cx), invoker, "after {keys}");
    }
    press(cx, "enter");
    assert_eq!(
        overlay(&shell, cx),
        Some(Overlay::TaskDetail("ORB-24".to_owned()))
    );
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            let mut updated = FixtureWorkspace::every_state();
            if let Some(crew) = updated.crew_mut("orbist") {
                crew.retain(|member| member.key != "ORB-24");
            }
            shell.replace_workspace(Rc::new(updated), window, cx);
        });
    });
    press(cx, "escape");
    assert_eq!(focus(cx), Focus::Composer);
    assert!(composer_focused(&shell, cx));
}

#[gpui::test]
fn cycle_recent_tabs(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::sample());
    let active = |cx: &mut gpui::VisualTestContext| {
        shell.read_with(cx, |shell, _| shell.session().active().to_owned())
    };
    cx.simulate_modifiers_change(gpui::Modifiers::control());
    press(cx, "ctrl-tab");
    press(cx, "ctrl-tab");
    cx.simulate_modifiers_change(gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(active(cx), "fieldnotes");
    let order: Vec<String> = shell.read_with(cx, |shell, _| shell.session().recent().to_vec());
    assert_eq!(order, ["fieldnotes", "orbist", "global"]);
    assert_eq!(
        FixtureWorkspace::sample()
            .first_mates()
            .first()
            .map(|mate| mate.id.clone()),
        Some("global".to_owned()),
        "Global stays pinned first"
    );
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.record_key(
                orbist_desktop::keys::Command::SwitchFirstMate,
                "alt-`",
                window,
                cx,
            )
        })
    })
    .ok();
    press(cx, "ctrl-tab");
    assert_eq!(active(cx), "fieldnotes", "old switcher key is released");
    press(cx, "alt-`");
    assert_eq!(active(cx), "orbist");
}

#[gpui::test]
fn expand_task_record(cx: &mut TestAppContext) {
    let mut record = TaskRecord::default();
    record.log("Transcript", "started the task");
    record.log("Progress", "retry 2 after a failed check");
    record.log("Placement", "account changed, moved to build host");
    record.log("Logs", "export API_TOKEN=abc123");
    assert_eq!(record.visible().len(), 0);
    record.toggle("Logs");
    assert_eq!(record.visible(), ["export API_TOKEN=••••"]);
    let (_, cx) = common::open_rows(cx, "Task record", record.summary());
    common::assert_spoken(cx, &record.summary());
}

#[gpui::test]
fn digest_quiet_work(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::sample());
    type_into(cx, "half a");
    for number in 0..40 {
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.receive(Event::Completion(format!("task {number} landed")), cx);
                shell.receive(Event::Discovery(format!("note {number}")), cx);
            });
        });
    }
    type_into(cx, " thought");
    assert_eq!(
        shell.read_with(cx, orbist_desktop::ui::Shell::composer_text),
        "half a thought"
    );
    assert!(composer_focused(&shell, cx));
    assert_eq!(overlay(&shell, cx), None);
    shell.read_with(cx, |shell, _| {
        assert_eq!(shell.inbox().digest.len(), 40);
        assert_eq!(shell.inbox().backlog.len(), 40);
        assert_eq!(shell.inbox().urgent.len(), 0);
    });
    assert_seen(cx, &["0 need you now, 40 completed, 40 in backlog"]);
}

#[gpui::test]
fn surface_urgent_events(cx: &mut TestAppContext) {
    let mut inbox = Inbox::default();
    inbox.receive(Event::Completion("routine".to_owned()));
    let (shell, cx) = open(cx, FixtureWorkspace::sample());
    for event in [
        Event::Incident("checkout is down, open the card".to_owned()),
        Event::Risk("a migration drops data, hold it".to_owned()),
        Event::Permission("publishing needs your approval".to_owned()),
    ] {
        cx.update(|_, cx| shell.update(cx, |shell, cx| shell.receive(event, cx)));
    }
    assert_seen(
        cx,
        &[
            "Production incident: checkout is down, open the card",
            "Irreversible risk: a migration drops data, hold it",
            "Permission needed: publishing needs your approval",
            "3 need you now, 0 completed, 0 in backlog",
        ],
    );
}

#[gpui::test]
fn review_visual_change(cx: &mut TestAppContext) {
    let (shell, cx) = open_cards(cx, vec![cases::prototype()]);
    assert_seen(cx, &["Snappy"]);
    assert!(!seen(cx, "Working preview"));
    assert!(!seen(cx, "Failed check log, show details"));
    assert!(!seen(cx, "drop.webm recorded on this computer"));
    for detail in 0..2 {
        cx.update(|_, cx| shell.update(cx, |shell, cx| shell.toggle_detail(detail, cx)));
    }
    assert_seen(
        cx,
        &["drop journey passed", "drop.webm recorded on this computer"],
    );
    let mut sandbox = Sandbox::new(&["set speed"]);
    assert!(sandbox.request(Capability::CardAction, "set speed"));
    assert!(!sandbox.request(Capability::Network, "fetch"));
    assert_eq!(overlay(&shell, cx), Some(Overlay::Cards));
}

#[gpui::test]
fn render_decision_figures(cx: &mut TestAppContext) {
    let cards = vec![
        cases::tradeoff(),
        cases::visual_edit(),
        cases::prototype(),
        cases::timing(),
        cases::handoff(),
    ];
    let kinds: Vec<_> = cards.iter().map(|card| card.figure.kind()).collect();
    assert_eq!(
        kinds,
        [
            "tradeoff map",
            "before and after",
            "prototype",
            "motion preview",
            "swimlane"
        ]
    );
    for card in &cards {
        assert_eq!(
            card.actions.iter().filter(|action| action.primary).count(),
            1
        );
    }
    let (_, cx) = open_cards(cx, cards.clone());
    for card in &cards {
        let figure = format!("Figure: {}", card.figure.kind());
        assert_seen(cx, &[&figure]);
        press(cx, &primary_key("shift-]"));
    }
}

#[gpui::test]
fn present_note_bands(cx: &mut TestAppContext) {
    let notes = cases::notes();
    assert_eq!(notes.len(), 6);
    for card in &notes {
        assert!(card.facts.len() <= 4, "{}", card.id);
        assert!(!matches!(card.figure, Figure::None));
        assert!(card.figure.highlighted() <= 1, "{}", card.id);
        assert!(card.primary_action().is_some());
    }
    let (shell, cx) = open_cards(cx, notes);
    assert_seen(
        cx,
        &[
            "Note, Fix the iOS framework search path",
            "Figure: rows",
            "Got it, ⏎",
            "More, show details",
        ],
    );
    assert!(!seen(cx, "Full record"));
    assert!(!shell.read_with(cx, |shell, _| shell.deck().detail_open("diff", 0)));
}

#[gpui::test]
fn match_crew_states(cx: &mut TestAppContext) {
    let workspace = FixtureWorkspace::every_state();
    let crew = workspace
        .first_mate("orbist")
        .map_or_else(Vec::new, |mate| mate.crew.clone());
    let rings: Vec<_> = [
        CrewState::Queued,
        CrewState::Working,
        CrewState::Asking,
        CrewState::Failed,
        CrewState::Landed,
    ]
    .map(CrewState::ring)
    .to_vec();
    assert_eq!(
        rings,
        [
            RingStyle::Dashed,
            RingStyle::Comet,
            RingStyle::Beacon,
            RingStyle::Broken,
            RingStyle::Ticked
        ]
    );
    let placed = orbit(&crew, 0.0);
    let y = |state| {
        placed
            .iter()
            .find(|placement| placement.state == state)
            .map_or(0.0, |placement| placement.y)
    };
    assert!(y(CrewState::Asking) > y(CrewState::Queued));
    assert!(y(CrewState::Failed) > y(CrewState::Working));
    assert!((motion::COMET_SECONDS - 1.4).abs() < f32::EPSILON);
    assert!((motion::THRUM_SECONDS - 1.1).abs() < f32::EPSILON);
    assert!((motion::BEACON_SECONDS - 3.2).abs() < f32::EPSILON);
    assert!((motion::FLICKER_SECONDS - 5.0).abs() < f32::EPSILON);
    assert_eq!((motion::FOLD_MILLIS, motion::GROW_MILLIS), (720, 360));
    assert!((motion::step_forward(motion::BEACON_SECONDS / 2.0) - 6.0).abs() < 0.001);
    assert!(motion::step_forward(0.0).abs() < 0.001);
    assert_ne!(theme::ember(), theme::lava());
    let (_, cx) = open(cx, workspace);
    for member in &crew {
        let pod = member.accessible_label();
        let rail = format!("{}: {pod}", state_group(member.state));
        assert_seen(cx, &[&pod, &rail]);
    }
}

fn state_group(state: CrewState) -> &'static str {
    match state {
        CrewState::Asking => "Asking you",
        CrewState::Failed => "Failed",
        CrewState::Working => "Working",
        CrewState::Queued => "Queued",
        CrewState::Blocked => "Blocked",
        CrewState::Landed => "Landed",
    }
}

#[gpui::test]
fn scale_typed_complexity(cx: &mut TestAppContext) {
    orbist_trace::skip!("Verify pod sizes and reduced-motion transition cancellation");
    let sizes: Vec<_> = (1..=4)
        .map(|complexity| PodSize::from_complexity(complexity).diameter())
        .collect();
    assert_eq!(sizes, [24.0, 32.0, 44.0, 58.0]);
    assert_eq!(PodSize::from_complexity(0), PodSize::Small);
    assert_eq!(PodSize::from_complexity(u8::MAX), PodSize::ExtraLarge);
    let (shell, cx) = open(cx, FixtureWorkspace::sample());
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            let mut grown = FixtureWorkspace::sample();
            if let Some(crew) = grown.crew_mut("orbist") {
                for member in crew {
                    member.size = PodSize::ExtraLarge;
                }
            }
            shell.replace_workspace(Rc::new(grown), window, cx);
        });
    });
    cx.run_until_parked();
    assert!(shell.read_with(cx, |shell, _| shell.grew("ORB-24")));
    cx.update(|_, cx| {
        cx.set_reduce_motion(true);
        shell.update(cx, |_, cx| cx.notify());
    });
    cx.run_until_parked();
    assert!(!shell.read_with(cx, |shell, _| shell.grew("ORB-24")));
}

#[gpui::test]
fn verify_type_and_motion(cx: &mut TestAppContext) {
    assert_eq!(theme::sans(), "Space Grotesk");
    assert_eq!(theme::mono(), "JetBrains Mono");
    assert_eq!(orbist_desktop::ui::CLOCK_FPS.to_bits(), 30.0_f32.to_bits());
    let (shell, cx) = open(cx, FixtureWorkspace::every_state());
    for percent in [80, 150] {
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.set_scale(Scale::clamped(percent), window, cx);
            });
        });
        assert!(!shell.read_with(cx, |shell, _| shell.clock_paused()));
        press(cx, &primary_key("j"));
        assert!(shell.read_with(cx, |shell, _| shell.clock_paused()));
        press(cx, "escape");
    }
    cx.update(|_, cx| cx.set_reduce_motion(true));
    assert!(shell.read_with(cx, |shell, cx| shell.clock_paused() || cx.reduce_motion()));
}

#[gpui::test]
fn read_static_decisions(cx: &mut TestAppContext) {
    let mut card = cases::tradeoff();
    if let Figure::Tradeoff { .. } = card.figure {
        card.figure = Figure::None;
        card.lead = "A newer figure is not supported here: SQLite is safest.".to_owned();
    }
    assert!(card.facts.iter().all(|fact| fact.tone == Tone::Plain));
    let (shell, cx) = open_cards(cx, vec![card]);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let first = format!("In memory, {}", keycap("1"));
    let second = format!("SQLite, {}", keycap("2"));
    assert_seen(
        cx,
        &[
            "A newer figure is not supported here: SQLite is safest.",
            &first,
            &second,
            "Use SQLite, ⏎",
        ],
    );
    press(cx, "enter");
    assert!(shell.read_with(cx, |shell, _| shell.deck().answer("tradeoff").is_some()));
}

#[gpui::test]
fn enter_alone_never_answers_a_decision(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::sample());
    press(cx, &primary_key("j"));
    press(cx, "enter");
    assert!(shell.read_with(cx, |shell, _| shell.deck().answer("ORB-24").is_none()));
    type_into(cx, "pair later");
    press(cx, "enter");
    assert!(shell.read_with(cx, |shell, _| shell.deck().answer("ORB-24").is_some()));
}
