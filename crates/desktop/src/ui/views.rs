use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled, div,
    px,
};
use gpui_component::input::Input;

use super::Shell;
use super::common::{button, control, dot, heading, icon, keycap, mono, size_of};
use super::stage::state_color;
use crate::keys::{Command, labelled};
use crate::model::{CrewState, Crewmate};
use crate::session::{Panel, Stage};
use crate::theme;

pub const TASK_GROUPS: [(&str, &[CrewState]); 4] = [
    ("Waiting", &[CrewState::Asking, CrewState::Failed]),
    ("Working", &[CrewState::Working]),
    ("Queued", &[CrewState::Queued]),
    ("Done", &[CrewState::Landed]),
];

fn crew(shell: &Shell) -> Vec<Crewmate> {
    shell
        .workspace
        .first_mate(shell.session.active())
        .map_or_else(Vec::new, |mate| mate.crew.clone())
}

fn page(title: &str, label: &'static str, cx: &mut Context<Shell>) -> gpui::Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .p(px(24.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    control("stage-title", Role::Heading, label)
                        .text_size(size_of(20.0))
                        .child(title.to_owned()),
                )
                .child(
                    button("close-stage", Command::Dismiss.accessible_label())
                        .p(px(4.0))
                        .child(keycap(Command::Dismiss.keycap()))
                        .on_click(cx.listener(|shell, _, window, cx| shell.dismiss(window, cx))),
                ),
        )
}

fn task_row(crew: &Crewmate, id: &'static str, cx: &mut Context<Shell>) -> AnyElement {
    let key = crew.key.clone();
    button(
        gpui::SharedString::from(format!("{id}-{}", crew.key)),
        format!("Open task {} {}", crew.key, crew.title),
    )
    .justify_start()
    .h(px(30.0))
    .px(px(8.0))
    .child(
        gpui::svg()
            .path(crew.provider.mark_path())
            .size(px(18.0))
            .flex_none()
            .text_color(state_color(crew.state)),
    )
    .child(mono(crew.key.clone(), 11.0).text_color(theme::quiet()))
    .child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(size_of(12.5))
            .child(crew.title.clone()),
    )
    .on_click(cx.listener(move |shell, _, window, cx| {
        shell.show_stage(Stage::Record(key.clone()), window, cx);
    }))
    .into_any_element()
}

fn group(
    label: &str,
    states: &[CrewState],
    members: &[Crewmate],
    id: &'static str,
    cx: &mut Context<Shell>,
) -> gpui::Div {
    let rows: Vec<_> = members
        .iter()
        .filter(|crew| states.contains(&crew.state))
        .map(|crew| task_row(crew, id, cx))
        .collect();
    let count = format!("{label}: {}", rows.len());
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            control(
                gpui::SharedString::from(format!("{id}-{label}")),
                Role::Heading,
                count,
            )
            .flex()
            .gap(px(6.0))
            .child(heading(label))
            .child(mono(rows.len().to_string(), 10.5).text_color(theme::quiet())),
        )
        .children(rows)
}

fn board(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let members = crew(shell);
    let columns = TASK_GROUPS.map(|(label, states)| {
        group(label, states, &members, "board", cx)
            .w(px(280.0))
            .flex_none()
    });
    page("Tasks", "Task board", cx)
        .child(div().flex().gap(px(16.0)).children(columns))
        .into_any_element()
}

fn record(shell: &Shell, key: &str, cx: &mut Context<Shell>) -> AnyElement {
    let Some(crew) = crew(shell).into_iter().find(|crew| crew.key == key) else {
        return page("Task", "Task record", cx)
            .child("This task is no longer here.")
            .into_any_element();
    };
    let branch = shell
        .workspace
        .first_mate(shell.session.active())
        .and_then(|mate| mate.branch.clone())
        .unwrap_or_else(|| "none".to_owned());
    let facts = [
        ("Status", crew.state.spoken().to_owned()),
        ("Model", crew.provider.name().to_owned()),
        ("Branch", branch),
        ("Runs on", crew.machine.clone()),
        ("Time", crew.elapsed.clone()),
        ("Files", crew.files.clone()),
    ]
    .map(|(name, value)| {
        control(name, Role::Label, format!("{name}: {value}"))
            .flex()
            .gap(px(12.0))
            .text_size(size_of(12.5))
            .child(div().w(px(80.0)).text_color(theme::quiet()).child(name))
            .child(value)
    });
    let plan = (0..crew.steps_total).map(|step| {
        div()
            .flex_1()
            .h(px(6.0))
            .rounded(px(3.0))
            .bg(if step < crew.steps_done {
                theme::accent()
            } else {
                theme::hover()
            })
    });
    let summary = format!("{} of {} done", crew.steps_done, crew.steps_total);
    page(&crew.title, "Task record", cx)
        .max_w(px(760.0))
        .child(mono(crew.key.clone(), 11.5).text_color(theme::quiet()))
        .children(facts)
        .child(
            control("plan", Role::Group, "Plan")
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(heading("Plan"))
                .child(div().flex().gap(px(3.0)).children(plan))
                .child(mono(summary, 11.5)),
        )
        .child(
            div()
                .text_size(size_of(13.0))
                .text_color(theme::muted())
                .child(crew.note.clone()),
        )
        .into_any_element()
}

fn browser(cx: &mut Context<Shell>) -> AnyElement {
    page("Browser", "Built-in browser", cx)
        .child(
            control("address", Role::Label, "Address: localhost preview")
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme::hairline())
                .flex()
                .items_center()
                .child(mono("localhost preview", 12.0)),
        )
        .child(
            div()
                .flex_1()
                .rounded(px(12.0))
                .border_1()
                .border_color(theme::hairline())
                .bg(theme::surface())
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme::quiet())
                .child("Pages the crew open appear here."),
        )
        .into_any_element()
}

fn knowledge(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let purpose = shell
        .workspace
        .first_mate(shell.session.active())
        .map_or_else(String::new, |mate| mate.purpose.clone());
    page("Knowledge", "Project knowledge", cx)
        .child(
            control("direction", Role::Label, format!("Direction: {purpose}"))
                .p(px(12.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(theme::hairline())
                .child(purpose),
        )
        .into_any_element()
}

fn viewer(shell: &Shell, index: usize, cx: &mut Context<Shell>) -> AnyElement {
    let cards = shell.cards();
    let card = shell.deck.current(&cards);
    let files = card.map_or_else(Vec::new, |card| card.evidence.clone());
    let from = card.map_or_else(String::new, |card| card.title.clone());
    let name = files.get(index).cloned().unwrap_or_default();
    let missing = shell.missing.contains(&name);
    let label = if missing {
        format!("{name} is missing")
    } else {
        format!("Evidence {name}, {} of {}", index + 1, files.len())
    };
    let zoom = format!("Zoom {}%", shell.zoom);
    let strip = files.iter().enumerate().map(|(position, file)| {
        button(("strip", position), format!("Show {file}"))
            .h(px(28.0))
            .px(px(8.0))
            .border_1()
            .border_color(if position == index {
                theme::accent()
            } else {
                theme::hairline()
            })
            .child(mono(file.clone(), 11.0))
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.show_stage(Stage::Viewer(position), window, cx);
            }))
    });
    let strip = strip.collect::<Vec<_>>();
    page("Evidence", "File viewer", cx)
        .bg(theme::void())
        .child(
            control("from-card", Role::Label, format!("From card {from}"))
                .text_color(theme::quiet())
                .child(format!("From card {from}")),
        )
        .child(
            control("media", Role::Image, label.clone())
                .flex_1()
                .rounded(px(12.0))
                .border_1()
                .border_color(theme::hairline())
                .bg(theme::surface())
                .flex()
                .items_center()
                .justify_center()
                .text_size(size_of(14.0 * f32::from(shell.zoom) / 100.0))
                .child(label),
        )
        .child(
            control("zoom", Role::Label, zoom.clone())
                .font_family(theme::MONO)
                .text_size(size_of(12.0))
                .child(zoom),
        )
        .child(div().flex().gap(px(8.0)).children(strip))
        .into_any_element()
}

pub fn stage(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    match shell.session.stage() {
        Stage::Orbit => None,
        Stage::Board => Some(board(shell, cx)),
        Stage::Browser => Some(browser(cx)),
        Stage::Knowledge => Some(knowledge(shell, cx)),
        Stage::Record(key) => Some(record(shell, &key.clone(), cx)),
        Stage::Viewer(index) => Some(viewer(shell, *index, cx)),
    }
}

pub fn greeting(shell: &Shell) -> AnyElement {
    let starts = [
        "Move my projects over",
        "Set up this computer",
        "Look through a folder",
        "Tell me what you can do",
    ]
    .into_iter()
    .enumerate()
    .map(|(index, text)| {
        let number = (index + 1).to_string();
        button(("start", index), labelled(text, &number))
            .justify_between()
            .w(px(360.0))
            .h(px(36.0))
            .px(px(12.0))
            .border_1()
            .border_color(theme::hairline())
            .child(text)
            .child(keycap(number))
    });
    let composer = div()
        .w(px(560.0))
        .h(px(48.0))
        .rounded_full()
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::composer())
        .px(px(16.0))
        .flex()
        .items_center()
        .child(Input::new(&shell.composer).appearance(false));
    div()
        .flex_1()
        .h_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .child(
            control("greeting", Role::Heading, "What should we work on first?")
                .text_size(size_of(32.0))
                .child("What should we work on first?"),
        )
        .child(
            div()
                .text_color(theme::muted())
                .child("Tell me in the message box. Or start with one:"),
        )
        .children(starts)
        .child(composer)
        .into_any_element()
}

pub fn panel(shell: &Shell, panel: Panel, cx: &mut Context<Shell>) -> AnyElement {
    let members = crew(shell);
    let (label, title) = match panel {
        Panel::Activity => ("Activity panel", "Activity"),
        Panel::Tasks => ("Tasks panel", "Tasks"),
    };
    let header = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            control("panel-title", Role::Heading, label)
                .flex_1()
                .text_size(size_of(14.0))
                .child(title),
        )
        .child(mono(shell.keymap.keycap(Command::FindTask), 10.5));
    let mut column = div()
        .w(px(300.0))
        .flex_none()
        .h_full()
        .border_r_1()
        .border_color(theme::hairline())
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(header);
    match panel {
        Panel::Tasks => {
            column = column.child(
                control("find-task", Role::SearchInput, "Find a task")
                    .h(px(30.0))
                    .px(px(8.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme::hairline())
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon("search", 12.0, theme::quiet()))
                    .child(
                        div()
                            .text_size(size_of(12.0))
                            .text_color(theme::quiet())
                            .child("Find a task"),
                    ),
            );
            for (label, states) in TASK_GROUPS {
                column = column.child(group(label, states, &members, "panel", cx));
            }
        }
        Panel::Activity => {
            let turns = shell
                .workspace
                .first_mate(shell.session.active())
                .map_or_else(Vec::new, |mate| mate.history.clone());
            column = column.children(turns.into_iter().enumerate().map(|(index, turn)| {
                control(("activity", index), Role::Label, turn.text.clone())
                    .flex()
                    .gap(px(8.0))
                    .text_size(size_of(12.5))
                    .child(dot(theme::accent(), 6.0))
                    .child(div().flex_1().child(turn.text))
            }));
        }
    }
    column.into_any_element()
}

pub fn notices(shell: &Shell) -> Option<AnyElement> {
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
    if lines.is_empty() {
        return None;
    }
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
            .p(px(12.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme::hairline_strong())
            .bg(theme::raised())
            .flex()
            .flex_col()
            .gap(px(6.0))
            .children(rows)
            .into_any_element(),
    )
}
