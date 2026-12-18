use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, canvas, div, px,
};
use gpui_component::input::Input;

use super::common::mark;
use super::common::{button, control, dot, heading, heading_in, icon, keycap, mono, size_of};
use super::draw::tesseract;
use super::stage::{crew_pod, glow, state_color};
use super::stages;
use super::{RETRY_KEY, Shell};
use crate::cues::Cue;
use crate::keys::{Command, keycap_for, labelled};
use crate::model::{CrewState, Crewmate, Event};
use crate::session::{Overlay, Panel, Stage};
use crate::theme;

const TASK_GROUPS: [(&str, &str, &[CrewState]); 4] = [
    (
        "Waiting",
        "Waiting on you",
        &[CrewState::Asking, CrewState::Failed],
    ),
    ("Working", "Working", &[CrewState::Working]),
    ("Queued", "Queued", &[CrewState::Queued, CrewState::Blocked]),
    ("Done", "Done · 7d", &[CrewState::Landed]),
];

pub fn crew(shell: &Shell) -> Vec<Crewmate> {
    shell
        .workspace
        .first_mate(shell.session.active())
        .map_or_else(Vec::new, |mate| mate.crew.clone())
}

fn task_row(crew: &Crewmate, id: &'static str, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Pure task row rendering in the Tasks panel");
    let key = crew.key.clone();
    button(
        gpui::SharedString::from(format!("{id}-{}", crew.key)),
        tr!("Open task {a0} {a1}", a0 = crew.key, a1 = crew.title),
    )
    .justify_start()
    .h(px(30.0))
    .px(px(8.0))
    .child(crew_pod(crew.provider, crew.state, 20.0))
    .child(mono(crew.key.clone(), 11.0).text_color(theme::quiet()))
    .child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(size_of(12.5))
            .child(crew.title.clone()),
    )
    .children(
        matches!(crew.state, CrewState::Queued | CrewState::Blocked)
            .then(|| icon("pause", 11.0, theme::quiet())),
    )
    .on_click(cx.listener(move |shell, _, window, cx| {
        shell.show_stage(Stage::Record(key.clone()), window, cx);
    }))
    .into_any_element()
}

pub fn group_count(id: &'static str, name: &str, shown: &str, count: usize) -> AnyElement {
    control(
        gpui::SharedString::from(format!("{id}-{name}")),
        Role::Heading,
        format!("{name}: {count}"),
    )
    .flex()
    .gap(px(6.0))
    .child(match (id, name) {
        ("panel", "Waiting") => heading_in(shown, theme::accent()),
        ("panel", "Working") => heading_in(shown, theme::ember()),
        _ => heading(shown),
    })
    .child(mono(count.to_string(), 10.5).text_color(theme::quiet()))
    .into_any_element()
}

fn group(
    name: &str,
    shown: &str,
    states: &[CrewState],
    members: &[Crewmate],
    cx: &mut Context<Shell>,
) -> gpui::Div {
    let rows: Vec<_> = members
        .iter()
        .filter(|crew| states.contains(&crew.state))
        .map(|crew| task_row(crew, "panel", cx))
        .collect();
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(group_count("panel", name, shown, rows.len()))
        .children(rows)
}

pub fn stage(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    match shell.session.stage() {
        Stage::Orbit | Stage::Viewer(_) => None,
        Stage::Board => Some(stages::board(shell, cx)),
        Stage::Browser => Some(stages::browser(shell, cx)),
        Stage::Knowledge => Some(stages::knowledge(shell, cx)),
        Stage::Record(key) => Some(stages::record(shell, &key.clone(), cx)),
    }
}

pub const STARTS: [(&str, &str); 3] = [
    ("Work in a folder on my computer", "folder"),
    ("Build something new", "plus"),
    ("Find something out", "search"),
];

pub fn start(typed: &str) -> Option<&'static str> {
    let number = typed.parse::<usize>().ok()?.checked_sub(1)?;
    STARTS.get(number).map(|(text, _)| *text)
}

fn start_tile(
    index: usize,
    text: &'static str,
    glyph: &'static str,
    cx: &mut Context<Shell>,
) -> impl IntoElement + use<> {
    let number = (index + 1).to_string();
    button(
        ("start", index),
        labelled(crate::locale::shown(text), &number),
    )
    .relative()
    .flex_col()
    .items_start()
    .justify_between()
    .w(px(200.0))
    .h(px(132.0))
    .p(px(14.0))
    .rounded(px(14.0))
    .border_1()
    .border_color(theme::hairline_strong())
    .bg(theme::raised())
    .child(
        div()
            .size(px(36.0))
            .rounded(px(9.0))
            .bg(theme::hover())
            .flex()
            .items_center()
            .justify_center()
            .child(icon(glyph, 18.0, theme::muted())),
    )
    .child(
        div()
            .absolute()
            .top(px(12.0))
            .right(px(12.0))
            .child(keycap(number)),
    )
    .child(
        div()
            .text_size(size_of(13.5))
            .child(crate::locale::shown(text)),
    )
    .on_click(cx.listener(move |shell, _, window, cx| {
        shell.start_with(text, window, cx);
    }))
}

fn hint(caps: &[&str], text: &str) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(size_of(11.5))
        .text_color(theme::quiet())
        .children(caps.iter().map(|cap| keycap((*cap).to_owned())))
        .child(text.to_owned())
}

fn greeting_composer(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Greeting shares the recording controls with the main composer");
    div()
        .w(px(560.0))
        .h(px(48.0))
        .rounded_full()
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::composer())
        .px(px(16.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(icon("brand", 18.0, theme::accent()))
        .child(
            div()
                .flex_1()
                .child(Input::new(&shell.composer).appearance(false)),
        )
        .child(shell.talk_control(cx))
        .child(shell.dictation.control(cx))
        .into_any_element()
}

pub fn greeting(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Greeting reflects whether a first mate can run");
    let starts = STARTS
        .iter()
        .enumerate()
        .map(|(index, (text, glyph))| start_tile(index, text, glyph, cx));
    let tiles = div().flex().gap(px(10.0)).children(starts);
    let migrate = button("migrate", tr!("Move my projects over"))
        .gap(px(6.0))
        .px(px(12.0))
        .h(px(30.0))
        .rounded_full()
        .border_1()
        .border_color(theme::hairline())
        .text_size(size_of(12.5))
        .text_color(theme::muted())
        .child(tr!("→ Move my projects over"))
        .on_click(cx.listener(|shell, _, window, cx| {
            shell.start_with(tr!("Move my projects over"), window, cx);
        }));
    let hero = control("first-mate-hero", Role::Image, tr!("First mate"))
        .size(px(150.0))
        .rounded_full()
        .shadow(glow(theme::accent_glow().opacity(0.3), 80.0))
        .child(
            canvas(
                |_, _, _| (),
                |bounds, (), window, _| tesseract(bounds.origin, 150.0, 0.0, window),
            )
            .size_full(),
        );
    let middle = div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(14.0))
        .child(hero)
        .child(
            control(
                "greeting",
                Role::Heading,
                tr!("What should we work on first?"),
            )
            .text_size(size_of(40.0))
            .font_weight(FontWeight::LIGHT)
            .child(tr!("What should we work on first?")),
        )
        .child(if shell.workspace.quotas().is_empty() {
            let add = tr!("Add an account for your first mate");
            button(add, add)
                .text_color(theme::accent())
                .child(add)
                .on_click(cx.listener(|shell, _, window, cx| {
                    shell.show_settings(crate::pages::SettingsTab::Intelligence, window, cx);
                }))
                .into_any_element()
        } else {
            div()
                .text_color(theme::muted())
                .child(tr!("Tell me in the message box."))
                .into_any_element()
        })
        .child(
            div()
                .mt(px(10.0))
                .text_size(size_of(11.0))
                .text_color(theme::quiet())
                .child(tr!("OR START WITH ONE:")),
        )
        .child(tiles)
        .child(div().w(px(360.0)).h(px(1.0)).bg(theme::hairline()))
        .child(migrate);
    div()
        .flex_1()
        .h_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .pb(px(8.0))
        .child(middle)
        .child(super::provider::placement(shell, cx))
        .child(greeting_composer(shell, cx))
        .child(
            div()
                .flex()
                .gap(px(14.0))
                .child(hint(&["1", "3"], tr!("pick a start")))
                .child(hint(&["Alt", "M"], tr!("Talk"))),
        )
        .into_any_element()
}

fn marks(members: &[Crewmate]) -> impl Iterator<Item = AnyElement> {
    TASK_GROUPS.into_iter().map(|(name, _, states)| {
        let count = members
            .iter()
            .filter(|crew| states.contains(&crew.state))
            .count();
        let state = states.first().copied().unwrap_or(CrewState::Queued);
        control(
            gpui::SharedString::from(format!("mark-{name}")),
            Role::Image,
            format!("{count} {}", name.to_lowercase()),
        )
        .flex()
        .items_center()
        .gap(px(3.0))
        .child(crew_pod_dot(state))
        .child(mono(count.to_string(), 11.0))
        .into_any_element()
    })
}

fn crew_pod_dot(state: CrewState) -> AnyElement {
    mark(Cue::crew(state), state_color(state), 10.0)
}

pub fn panel(shell: &Shell, panel: Panel, cx: &mut Context<Shell>) -> gpui::Stateful<gpui::Div> {
    orbist_trace::skip!("Render the seven-day completion group");
    let mut members = crew(shell);
    if matches!(panel, Panel::Tasks) {
        members.retain(|member| {
            member.state != CrewState::Landed || shell.workspace.recent_completion(&member.key)
        });
    }
    let (label, title, glyph) = match panel {
        Panel::Batches => (tr!("Batches panel"), tr!("Batches"), "batch"),
        Panel::Activity => (tr!("Activity panel"), tr!("Activity"), "activity"),
        Panel::Tasks => (tr!("Tasks panel"), tr!("Tasks"), "list"),
    };
    let chevron = button("collapse-panel", tr!("Collapse {title}", title = title))
        .size(px(20.0))
        .text_size(size_of(10.0))
        .child("▾")
        .on_click(cx.listener(move |shell, _, _, cx| shell.toggle_panel(panel, cx)));
    let mut header = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(chevron)
        .child(icon(glyph, 13.0, theme::muted()))
        .child(
            control("panel-title", Role::Heading, label)
                .flex_1()
                .child(heading(title)),
        );
    let mut batches = Vec::new();
    if panel == Panel::Batches {
        batches = shell.sources().batches();
        header = header.child(mono(batches.len().to_string(), 11.0));
    }
    if panel == Panel::Tasks {
        let tooltip = tr!(
            "Search tasks, {a0}",
            a0 = shell.keymap.keycap(Command::FindTask)
        );
        header = header.children(marks(&members)).child(
            button("find-task", tr!("Find a task"))
                .aria_description(tooltip)
                .size(px(22.0))
                .child(icon("search", 12.0, theme::quiet()))
                .on_click(cx.listener(|shell, _, window, cx| {
                    shell.open_overlay(Overlay::Search, window, cx);
                })),
        );
    }
    if panel == Panel::Activity
        && let Some(latest) = shell.workspace.activity(shell.session.active()).last()
    {
        let age = tr!("Latest activity {age}", age = latest.age);
        header = header.child(
            control("latest-activity", Role::Label, age)
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_color(theme::quiet())
                .child(mark(
                    Cue::crew(latest.state),
                    state_color(latest.state),
                    8.0,
                ))
                .child(mono(latest.age.clone(), 11.0)),
        );
    }
    let mut card = div()
        .id(("panel-card", panel as usize))
        .min_h_0()
        .overflow_y_scroll()
        .rounded(px(14.0))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::surface())
        .p(px(10.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(header);
    match panel {
        Panel::Batches => {
            card = batches_panel(card, &batches, cx);
        }
        Panel::Tasks => {
            for (name, shown, states) in TASK_GROUPS {
                card = card.child(group(name, shown, states, &members, cx));
            }
        }
        Panel::Activity => {
            card = activity_panel(shell, card);
        }
    }
    card
}

fn batches_panel(
    mut card: gpui::Stateful<gpui::Div>,
    batches: &[crate::sources::BatchMember],
    cx: &mut Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    orbist_trace::skip!("Read-only rendering of delivery batches");
    if batches.is_empty() {
        card = card.child(heading(tr!("Nothing to show right now")));
    }
    card.children(
        batches
            .iter()
            .enumerate()
            .map(|(index, member)| batch_row(index, member, cx)),
    )
}

fn batch_row(
    index: usize,
    member: &crate::sources::BatchMember,
    cx: &mut Context<Shell>,
) -> AnyElement {
    use orbist_engine::execution::forge::live::Step;
    orbist_trace::skip!("Project delivery steps into a labelled four-segment strip");
    let project = member.project;
    let (done, state) = match member.step {
        Step::Open => (0, tr!("Open PR")),
        Step::Check => (1, tr!("Check")),
        Step::Review => (2, tr!("Review")),
        Step::Merge => (3, tr!("Merge")),
        Step::Deploy | Step::Complete => (4, tr!("Merged")),
        Step::Cancelled => (0, tr!("Cancelled")),
    };
    let status = if member.held {
        tr!("Held · {state}", state = state)
    } else if member.paused && done < 4 && member.step != Step::Cancelled {
        tr!("Paused · {state}", state = state)
    } else {
        state.to_owned()
    };
    let title = tr!(
        "{project} · {task}",
        project = member.name,
        task = member.task
    );
    let strip = div().flex().gap(px(3.0)).children((0..4).map(|step| {
        div().flex_1().h(px(4.0)).rounded_full().bg(if step < done {
            theme::accent()
        } else {
            theme::hairline_strong()
        })
    }));
    button(
        ("batch-member", index),
        tr!("{title} · {status}", title = title, status = status),
    )
    .flex_col()
    .flex_none()
    .items_start()
    .gap(px(5.0))
    .p(px(6.0))
    .child(mono(title, 12.0).w_full().truncate())
    .child(strip.w_full())
    .child(mono(status, 11.0).text_color(theme::muted()))
    .on_click(cx.listener(move |shell, _, window, cx| {
        shell.show_settings(crate::pages::SettingsTab::ProjectPage(project), window, cx);
    }))
    .into_any_element()
}

fn activity_panel(shell: &Shell, mut card: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    orbist_trace::skip!("Renders recalled context, activity events, and recent turns");
    let events = shell.workspace.activity(shell.session.active());
    let mate = shell.workspace.first_mate(shell.session.active());
    let turns = mate.map_or_else(Vec::new, |mate| mate.history.clone());
    let recalled = mate.map_or_else(Vec::new, |mate| mate.recalled.clone());
    if !recalled.is_empty() {
        card = card.child(heading(tr!("Recalled context"))).children(
            recalled.into_iter().enumerate().map(|(index, line)| {
                control(("recalled", index), Role::Label, line.clone())
                    .text_size(size_of(12.0))
                    .text_color(theme::muted())
                    .child(line)
            }),
        );
    }
    let turns = if events.is_empty() { turns } else { Vec::new() };
    if !events.is_empty() {
        card = card.child(event_rail(events));
    }
    card.children(turns.into_iter().enumerate().map(|(index, turn)| {
        control(("activity", index), Role::Label, turn.text.clone())
            .flex()
            .gap(px(8.0))
            .text_size(size_of(12.5))
            .child(dot(theme::accent(), 6.0))
            .child(div().flex_1().min_w_0().truncate().child(turn.text))
    }))
}

fn event_rail(events: Vec<Event>) -> gpui::Div {
    let rows = events.into_iter().enumerate().map(|(index, event)| {
        let Event {
            key,
            text,
            age,
            state,
        } = event;
        control(
            ("event", index),
            Role::Label,
            format!("{key}, {text}, {age}"),
        )
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(26.0))
        .text_size(size_of(12.5))
        .child(
            div()
                .w(px(12.0))
                .flex_none()
                .flex()
                .justify_center()
                .py(px(2.0))
                .bg(theme::surface())
                .child(mark(Cue::crew(state), state_color(state), 8.0)),
        )
        .child(mono(key, 11.0))
        .child(div().flex_1().min_w_0().truncate().child(text))
        .child(mono(age, 11.0).text_color(theme::quiet()))
    });
    div()
        .relative()
        .flex()
        .flex_col()
        .child(
            div()
                .absolute()
                .left(px(5.5))
                .top(px(4.0))
                .bottom(px(4.0))
                .w(px(1.0))
                .bg(theme::hairline_strong()),
        )
        .children(rows)
}

fn action(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    button(id, label)
        .text_size(size_of(12.5))
        .text_color(theme::ember())
        .child(label)
}

fn unsent_actions(keyed: bool, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let retry = action("resend", tr!("Retry"))
        .on_click(cx.listener(|shell, _, _, cx| shell.resend(cx)))
        .children(keyed.then(|| keycap(keycap_for(RETRY_KEY))));
    vec![
        retry.into_any_element(),
        action("copy-unsent", tr!("Copy"))
            .on_click(cx.listener(|shell, _, _, cx| shell.copy_unsent(cx)))
            .into_any_element(),
        action("discard-unsent", tr!("Discard"))
            .on_click(cx.listener(|shell, _, _, cx| shell.discard_unsent(cx)))
            .into_any_element(),
    ]
}

fn reconnect_actions(cx: &mut Context<Shell>) -> Vec<AnyElement> {
    orbist_trace::skip!("Builds the button whose click is traced by reconnect_service");
    vec![
        action("reconnect-service", tr!("Reconnect"))
            .on_click(cx.listener(|shell, _, window, cx| shell.reconnect_service(window, cx)))
            .into_any_element(),
    ]
}

fn service_actions(asking: bool, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let action = |id, label| action(id, label);
    let cap = || keycap(keycap_for(RETRY_KEY));
    let retry = cx.listener(|shell, _, _, cx| shell.retry_service(cx));
    if !asking {
        return vec![
            action("retry-service", tr!("Retry"))
                .child(cap())
                .on_click(retry)
                .into_any_element(),
        ];
    }
    vec![
        action("confirm-retry", tr!("Pause and retry"))
            .child(cap())
            .on_click(retry)
            .into_any_element(),
        action("keep-running", tr!("Keep running"))
            .on_click(cx.listener(|shell, _, _, cx| shell.keep_running(cx)))
            .into_any_element(),
    ]
}

pub fn notices(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    orbist_trace::skip!("Renders existing notices and service status on each frame");
    let mut lines: Vec<(String, gpui::Hsla)> = shell
        .inbox
        .urgent
        .iter()
        .map(|fact| (fact.spoken(), theme::lava()))
        .collect();
    let received = !(shell.inbox.urgent.is_empty()
        && shell.inbox.digest.is_empty()
        && shell.inbox.backlog.is_empty());
    if received {
        lines.push((shell.inbox.announcement(), theme::muted()));
    }
    lines.extend(shell.notice.clone().map(|text| (text, theme::ember())));
    let service = shell.workspace.service();
    let actions = service.as_ref().map_or_default(|service| {
        if service.retry {
            service_actions(
                shell.pages.confirming_retry && !service.pauses.is_empty(),
                cx,
            )
        } else if service.reconnect {
            reconnect_actions(cx)
        } else {
            Vec::new()
        }
    });
    lines.extend(service.map(|service| {
        let asking = shell.pages.confirming_retry && !service.pauses.is_empty();
        let text = if asking {
            tr!(
                "Retrying restarts the service and pauses this work until it is back: {work}",
                work = service.pauses.join(", ")
            )
            .to_owned()
        } else {
            service.text
        };
        (text, theme::ember())
    }));
    let unsent = shell.workspace.unsent();
    let service_retry = !actions.is_empty();
    let held = unsent
        .as_ref()
        .map_or_default(|_| unsent_actions(!service_retry, cx));
    lines.extend(unsent.map(|unsent| {
        let words: String = unsent.words.chars().take(120).collect();
        (
            tr!("Not sent: {words}", words = words).to_owned(),
            theme::ember(),
        )
    }));
    let waiting = shell.workspace.notices();
    if lines.is_empty() && waiting.is_empty() {
        return None;
    }
    let followable = waiting.into_iter().enumerate().map(|(index, notice)| {
        let id = notice.id;
        button(("notice-link", index), notice.text.clone())
            .text_size(size_of(12.5))
            .text_color(theme::ember())
            .child(notice.text)
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.follow_notice(&id, window, cx);
            }))
    });
    let rows = lines.into_iter().enumerate().map(|(index, (text, color))| {
        control(("notice", index), Role::Alert, text.clone())
            .text_size(size_of(12.5))
            .text_color(color)
            .child(text)
    });
    Some(
        div()
            .absolute()
            .right(px(72.0))
            .bottom(px(44.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme::hairline_strong())
            .bg(theme::raised())
            .flex()
            .flex_col()
            .gap(px(6.0))
            .children(rows)
            .children(followable)
            .child(div().flex().gap(px(12.0)).children(actions))
            .children((!held.is_empty()).then(|| div().flex().gap(px(12.0)).children(held)))
            .into_any_element(),
    )
}

fn recovery_facts(recovery: &crate::model::StoreRecovery) -> AnyElement {
    orbist_trace::skip!("Renders static store recovery facts without mutating state");
    let fact_row = |id: &'static str, label: &'static str, value: String| {
        control(id, Role::Label, format!("{label}: {value}"))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .py(px(6.0))
            .min_w_0()
            .w_full()
            .child(
                div()
                    .text_size(size_of(12.0))
                    .text_color(theme::muted())
                    .child(label),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(size_of(13.0))
                    .text_color(theme::text())
                    .child(value),
            )
    };
    div()
        .flex()
        .flex_col()
        .p(px(12.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::raised())
        .child(fact_row(
            "store-recovery-reason",
            tr!("Reason"),
            recovery.detail.clone(),
        ))
        .child(fact_row(
            "store-recovery-path",
            tr!("Original data"),
            recovery.preserved.clone(),
        ))
        .child(fact_row(
            "store-recovery-starts",
            tr!("Starts"),
            tr!("Local and remote starts held").to_owned(),
        ))
        .into_any_element()
}

pub fn store_recovery(
    shell: &Shell,
    recovery: &crate::model::StoreRecovery,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Renders the store recovery screen without mutating saved data");
    let title = match recovery.kind {
        crate::model::StoreRecoveryKind::Newer => tr!("Saved data is from a newer Orbist"),
        crate::model::StoreRecoveryKind::Migration => tr!("Saved data upgrade did not finish"),
        crate::model::StoreRecoveryKind::Damaged => tr!("Saved data could not be opened"),
    };
    let lead = tr!(
        "Your original files were left unchanged. Local and remote starts are held until recovery finishes."
    );
    let mut card = div()
        .w(px(560.0))
        .max_w_full()
        .p(px(24.0))
        .rounded(px(16.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::surface())
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            control("store-recovery-title", Role::Heading, title)
                .text_size(size_of(20.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            control("store-recovery-lead", Role::Label, lead)
                .text_size(size_of(13.5))
                .text_color(theme::muted())
                .child(lead),
        )
        .child(recovery_facts(recovery));
    if shell.pages.recovery_guide {
        let guide = tr!(
            "Open this folder with a compatible Orbist build, or restore a known-good backup before retrying."
        );
        card = card.child(
            control("store-recovery-guide", Role::Label, guide)
                .p(px(10.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme::hairline())
                .text_size(size_of(12.5))
                .text_color(theme::muted())
                .child(guide),
        );
    }
    card = card.child(
        div()
            .flex()
            .gap(px(10.0))
            .pt(px(4.0))
            .child(
                button("store-recovery-retry", tr!("Retry"))
                    .h(px(34.0))
                    .px(px(16.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(theme::accent())
                    .bg(theme::accent_fill())
                    .text_size(size_of(13.0))
                    .text_color(theme::accent())
                    .child(tr!("Retry"))
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.workspace.retry_service();
                        cx.notify();
                    })),
            )
            .child(
                button("store-recovery-recover", tr!("Recover"))
                    .h(px(34.0))
                    .px(px(16.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(theme::hairline_strong())
                    .text_size(size_of(13.0))
                    .text_color(theme::text())
                    .child(tr!("Recover"))
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.run_setting(&crate::pages::Intent::ToggleRecoveryGuide, window, cx);
                    })),
            ),
    );
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .p(px(32.0))
        .child(card)
        .into_any_element()
}
