use std::f32::consts::TAU;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, canvas, div, px, relative,
};

use super::Shell;
use super::common::{button, control, heading, icon, keycap, mono, size_of};
use super::draw::Brush;
use super::stage::{crew_pod, state_color};
use super::views::{crew, group_count};
use crate::keys::{Command, keycap_for, labelled};
use crate::model::{CrewState, Crewmate};
use crate::session::Stage;
use crate::theme;

pub const BROWSER_TAB: usize = 6;
const TABS: [&str; 7] = [
    "Info", "Timeline", "Cards", "Files", "Activity", "Crewmate", "Browser",
];
const STEPS: [&str; 6] = [
    "Read the task",
    "Make the plan",
    "Change the code",
    "Run checks",
    "Review",
    "Hand over",
];

fn close(cx: &mut Context<Shell>) -> AnyElement {
    button("close-stage", Command::Dismiss.accessible_label())
        .p(px(4.0))
        .child(keycap(Command::Dismiss.keycap()))
        .on_click(cx.listener(|shell, _, window, cx| shell.dismiss(window, cx)))
        .into_any_element()
}

fn frame(children: Vec<AnyElement>) -> AnyElement {
    div()
        .size_full()
        .p(px(20.0))
        .flex()
        .justify_center()
        .child(
            div()
                .w_full()
                .max_w(px(1000.0))
                .h_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .rounded(px(14.0))
                .border_1()
                .border_color(theme::hairline_strong())
                .bg(theme::raised())
                .children(children),
        )
        .into_any_element()
}

fn title(text: &str, label: &'static str) -> AnyElement {
    control("stage-title", Role::Heading, label)
        .text_size(size_of(18.0))
        .child(text.to_owned())
        .into_any_element()
}

fn chip(id: impl Into<SharedString>, text: String, current: bool) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    button(id, text.clone())
        .role(Role::Tab)
        .aria_selected(current)
        .h(px(26.0))
        .px(px(10.0))
        .rounded_full()
        .border_1()
        .border_color(if current {
            theme::accent().opacity(0.6)
        } else {
            theme::hairline()
        })
        .text_size(size_of(12.0))
        .child(text)
}

fn sentence(state: CrewState) -> &'static str {
    match state {
        CrewState::Queued => "Queued",
        CrewState::Working => "Working",
        CrewState::Asking => "Asking",
        CrewState::Failed => "Failed",
        CrewState::Landed => "Landed",
    }
}

fn word(state: CrewState) -> &'static str {
    match state {
        CrewState::Queued => "queued",
        CrewState::Working => "working",
        CrewState::Asking => "asking",
        CrewState::Failed => "failed",
        CrewState::Landed => "landed",
    }
}

fn tile(crew: &Crewmate, cx: &mut Context<Shell>) -> AnyElement {
    let key = crew.key.clone();
    button(
        SharedString::from(format!("board-{}", crew.key)),
        format!("Open task {} {}", crew.key, crew.title),
    )
    .justify_start()
    .gap(px(10.0))
    .min_h(px(62.0))
    .px(px(10.0))
    .border_1()
    .border_color(theme::hairline())
    .bg(theme::surface())
    .child(
        div()
            .w(px(60.0))
            .flex_none()
            .flex()
            .justify_center()
            .child(crew_pod(
                crew.provider,
                crew.state,
                crew.size.diameter().min(52.0),
            )),
    )
    .child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(mono(crew.key.clone(), 10.5).text_color(theme::quiet()))
            .child(
                div()
                    .truncate()
                    .text_size(size_of(12.5))
                    .child(crew.title.clone()),
            ),
    )
    .child(
        div()
            .text_size(size_of(11.0))
            .text_color(state_color(crew.state))
            .child(word(crew.state)),
    )
    .on_click(cx.listener(move |shell, _, window, cx| {
        shell.show_stage(Stage::Record(key.clone()), window, cx);
    }))
    .into_any_element()
}

fn board_header(shell: &Shell, total: usize, cx: &mut Context<Shell>) -> AnyElement {
    let projects = shell.workspace.first_mates().iter().map(|mate| {
        let current = shell.session.active() == mate.id;
        chip(
            format!("Project {}", mate.name),
            format!("{} {}", mate.name, mate.crew.len()),
            current,
        )
    });
    let views = ["Board", "Backlog", "Done · 7d", "By tag"]
        .into_iter()
        .enumerate()
        .map(|(index, name)| chip(name, name.to_owned(), index == 0));
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(16.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(title("Tasks", "Task board"))
                .child(mono(format!("{total} tasks"), 11.5).text_color(theme::quiet()))
                .children(projects)
                .child(div().flex_1())
                .child(
                    control("board-find", Role::SearchInput, "Find, /")
                        .w(px(180.0))
                        .h(px(28.0))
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
                                .flex_1()
                                .text_size(size_of(12.0))
                                .text_color(theme::quiet())
                                .child("Find"),
                        )
                        .child(keycap("/")),
                )
                .child(close(cx)),
        )
        .child(div().flex().gap(px(6.0)).children(views))
        .into_any_element()
}

fn waiting_band(members: &[Crewmate], cx: &mut Context<Shell>) -> AnyElement {
    let waiting: Vec<_> = members
        .iter()
        .filter(|crew| matches!(crew.state, CrewState::Asking | CrewState::Failed))
        .collect();
    div()
        .mx(px(16.0))
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme::accent().opacity(0.35))
        .bg(theme::accent_wash())
        .child(
            div()
                .flex()
                .justify_between()
                .child(group_count(
                    "board",
                    "Waiting",
                    "Waiting on you",
                    waiting.len(),
                ))
                .child(
                    button("show-all", labelled("Show all", "W"))
                        .px(px(8.0))
                        .text_size(size_of(11.5))
                        .child("Show all")
                        .child(keycap("W")),
                ),
        )
        .child(
            div().flex().gap(px(8.0)).children(
                waiting
                    .iter()
                    .map(|crew| div().flex_1().min_w_0().child(tile(crew, cx))),
            ),
        )
        .into_any_element()
}

fn board_columns(members: &[Crewmate], cx: &mut Context<Shell>) -> AnyElement {
    let columns = [
        ("Queued", "Queued", CrewState::Queued),
        ("Working", "Working", CrewState::Working),
        ("Done", "Done · 7d", CrewState::Landed),
    ]
    .map(|(name, shown, state)| {
        let tiles: Vec<_> = members
            .iter()
            .filter(|crew| crew.state == state)
            .map(|crew| tile(crew, cx))
            .collect();
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(group_count("board", name, shown, tiles.len()))
            .children(tiles)
    });
    div()
        .id("board-columns")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .gap(px(12.0))
        .p(px(16.0))
        .children(columns)
        .into_any_element()
}

pub fn board(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let members = crew(shell);
    let header = board_header(shell, members.len(), cx);
    let band = waiting_band(&members, cx);
    let body = board_columns(&members, cx);
    let footer = div()
        .flex()
        .justify_between()
        .px(px(16.0))
        .py(px(10.0))
        .border_t_1()
        .border_color(theme::hairline())
        .child(chip("Dropped", "Dropped · 0".to_owned(), false))
        .child(mono(format!("1-{0} of {0}", members.len()), 11.5).text_color(theme::quiet()))
        .into_any_element();
    frame(vec![header, band, body, footer])
}

fn state_pill(crew: &Crewmate) -> AnyElement {
    let color = state_color(crew.state);
    let text = format!("{}, {}", sentence(crew.state), crew.note);
    control(
        "state-pill",
        Role::Label,
        format!("State {}", word(crew.state)),
    )
    .flex()
    .items_center()
    .gap(px(6.0))
    .max_w(px(320.0))
    .px(px(10.0))
    .py(px(4.0))
    .rounded_full()
    .bg(color.opacity(0.12))
    .text_size(size_of(12.0))
    .child(div().size(px(6.0)).flex_none().rounded_full().bg(color))
    .child(div().truncate().text_color(theme::muted()).child(text))
    .into_any_element()
}

fn record_head(
    shell: &Shell,
    crew: &Crewmate,
    selected: usize,
    label: &'static str,
    cx: &mut Context<Shell>,
) -> Vec<AnyElement> {
    let head = div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .px(px(16.0))
        .py(px(12.0))
        .child(crew_pod(crew.provider, crew.state, 40.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(title(&crew.title, label))
                .child(
                    mono(
                        format!("{} · {} · {}", crew.key, crew.provider.name(), crew.elapsed),
                        11.5,
                    )
                    .text_color(theme::quiet()),
                ),
        )
        .child(state_pill(crew))
        .child(close(cx))
        .into_any_element();
    let key = crew.key.clone();
    let tabs = TABS.into_iter().enumerate().map(|(index, name)| {
        let number = (index + 1).to_string();
        let key = key.clone();
        chip(name, name.to_owned(), index == selected)
            .aria_label(labelled(name, &number))
            .debug_selector({
                let label = labelled(name, &number);
                move || label
            })
            .child(keycap(number))
            .on_click(cx.listener(move |shell, _, window, cx| {
                if index == BROWSER_TAB {
                    shell.show_stage(Stage::Browser, window, cx);
                } else {
                    shell.show_stage(Stage::Record(key.clone()), window, cx);
                    shell.views.record_tab = index;
                }
            }))
    });
    let _ = shell;
    vec![
        head,
        div()
            .flex()
            .gap(px(4.0))
            .px(px(16.0))
            .pb(px(8.0))
            .border_b_1()
            .border_color(theme::hairline())
            .children(tabs)
            .into_any_element(),
    ]
}

fn facts(shell: &Shell, crew: &Crewmate) -> AnyElement {
    let target = shell
        .workspace
        .first_mate(shell.session.active())
        .and_then(|mate| mate.branch.clone())
        .unwrap_or_else(|| "none".to_owned());
    let cells = [
        ("intelligence", "Model", crew.provider.name().to_owned()),
        ("usage", "Size", crew.size.letter().to_owned()),
        (
            "branch",
            "Branch",
            format!("{}-work", crew.key.to_lowercase()),
        ),
        ("check", "Status", crew.state.spoken().to_owned()),
        ("projects", "Delivery", "Pull request".to_owned()),
        ("clock", "Time", crew.elapsed.clone()),
        ("monitor", "Runs on", crew.machine.clone()),
        ("doc", "Files", crew.files.clone()),
        ("knowledge", "Goes into", target),
    ]
    .map(|(glyph, name, value)| {
        control(name, Role::Label, format!("{name}: {value}"))
            .flex()
            .items_center()
            .gap(px(10.0))
            .w(relative(0.333))
            .h(px(52.0))
            .px(px(12.0))
            .border_1()
            .border_color(theme::hairline_faint())
            .child(icon(glyph, 14.0, theme::quiet()))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(heading(name))
                    .child(mono(value, 12.0).truncate()),
            )
    });
    div()
        .flex()
        .flex_wrap()
        .rounded(px(10.0))
        .bg(theme::surface())
        .children(cells)
        .into_any_element()
}

fn plan(crew: &Crewmate) -> AnyElement {
    let steps = (0..crew.steps_total).zip(STEPS).map(|(step, name)| {
        let (fill, text) = if step < crew.steps_done {
            (theme::accent(), theme::text())
        } else if step == crew.steps_done && crew.state != CrewState::Landed {
            (theme::ember(), theme::text())
        } else {
            (theme::hover(), theme::quiet())
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(div().h(px(4.0)).rounded(px(2.0)).bg(fill))
            .child(
                div()
                    .truncate()
                    .text_size(size_of(11.5))
                    .text_color(text)
                    .child(name),
            )
    });
    let summary = format!("{} of {} done", crew.steps_done, crew.steps_total);
    control("plan", Role::Group, "Plan")
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .child(heading("Plan"))
                .child(mono(summary, 11.5).text_color(theme::quiet())),
        )
        .child(div().flex().gap(px(4.0)).children(steps))
        .into_any_element()
}

fn tab_body(shell: &Shell, crew: &Crewmate, tab: usize) -> Vec<AnyElement> {
    if tab == 0 {
        return vec![
            facts(shell, crew),
            plan(crew),
            div()
                .text_size(size_of(13.0))
                .text_color(theme::muted())
                .child(crew.note.clone())
                .into_any_element(),
        ];
    }
    let name = TABS.get(tab).copied().unwrap_or("Info");
    let text = match name {
        "Timeline" => format!("Started {} ago on {}", crew.elapsed, crew.machine),
        "Files" => format!("{} changed", crew.files),
        "Crewmate" => format!("{}, size {}", crew.provider.name(), crew.size.letter()),
        _ => crew.note.clone(),
    };
    vec![
        control("tab-heading", Role::Heading, name)
            .child(heading(name))
            .into_any_element(),
        div()
            .text_size(size_of(13.0))
            .text_color(theme::muted())
            .child(text)
            .into_any_element(),
    ]
}

pub fn record(shell: &Shell, key: &str, cx: &mut Context<Shell>) -> AnyElement {
    let Some(crew) = crew(shell).into_iter().find(|crew| crew.key == key) else {
        return frame(vec![
            title("Task", "Task record"),
            div()
                .child("This task is no longer here.")
                .into_any_element(),
            close(cx),
        ]);
    };
    let tab = shell.views.record_tab;
    let mut parts = record_head(shell, &crew, tab, "Task record", cx);
    parts.push(
        div()
            .id("record-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .p(px(16.0))
            .children(tab_body(shell, &crew, tab))
            .into_any_element(),
    );
    let action = crew.state.primary_action();
    parts.push(
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(16.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme::hairline())
            .child(
                button("drop-task", "Drop task")
                    .h(px(30.0))
                    .text_size(size_of(12.5))
                    .px(px(12.0))
                    .border_1()
                    .border_color(theme::hairline())
                    .child(icon("trash", 13.0, theme::muted()))
                    .child("Drop task"),
            )
            .child(
                button("record-action", labelled(action, &Command::Open.keycap()))
                    .h(px(30.0))
                    .text_size(size_of(12.5))
                    .px(px(12.0))
                    .border_1()
                    .border_color(theme::accent())
                    .bg(theme::accent_wash())
                    .child(action)
                    .child(keycap(Command::Open.keycap())),
            )
            .into_any_element(),
    );
    frame(parts)
}

fn skeleton(width: f32) -> gpui::Div {
    div()
        .h(px(7.0))
        .w(relative(width))
        .rounded(px(3.0))
        .bg(theme::hover())
}

fn page_picture(pointer: Option<&Crewmate>) -> gpui::Div {
    let tile = |lit: bool| {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(14.0))
            .h(px(110.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(if lit {
                theme::ember()
            } else {
                theme::hairline()
            })
            .child(skeleton(0.5))
            .child(skeleton(0.9))
            .child(skeleton(0.7))
    };
    let mark = pointer.map(|crew| {
        div()
            .absolute()
            .left(relative(0.55))
            .top(px(120.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                gpui::svg()
                    .path(crew.provider.mark_path())
                    .size(px(18.0))
                    .text_color(theme::ember()),
            )
            .child(mono(crew.provider.name(), 10.5).text_color(theme::ember()))
    });
    div()
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .p(px(20.0))
        .child(skeleton(0.3))
        .child(skeleton(0.55))
        .child(
            div()
                .flex()
                .gap(px(12.0))
                .child(tile(false))
                .child(tile(true))
                .child(tile(false)),
        )
        .child(skeleton(0.95))
        .child(skeleton(0.8))
        .children(mark)
}

fn tool(label: &str, text: &str, color: gpui::Hsla) -> gpui::Stateful<gpui::Div> {
    button(
        SharedString::from(format!("browser-{label}")),
        label.to_owned(),
    )
    .h(px(30.0))
    .px(px(10.0))
    .border_1()
    .border_color(color.opacity(0.4))
    .text_size(size_of(12.5))
    .text_color(color)
    .child(text.to_owned())
}

fn browser_chrome(held: bool, cx: &mut Context<Shell>) -> AnyElement {
    let control_label = if held {
        "Return control"
    } else {
        "Take control"
    };
    let tint = if held { theme::violet() } else { theme::text() };
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(16.0))
        .py(px(8.0))
        .child(tool("Back", "←", theme::muted()))
        .child(tool("Forward", "→", theme::muted()))
        .child(tool("Reload", "↻", theme::muted()))
        .child(
            control(
                "address",
                Role::Label,
                "Address: localhost:5173, not secure",
            )
            .flex_1()
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme::hairline())
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(icon("alert", 12.0, theme::ember()))
            .child(mono("localhost:5173", 12.0))
            .child(
                div()
                    .text_size(size_of(11.5))
                    .text_color(theme::ember())
                    .child("Not secure"),
            ),
        )
        .child(
            tool(control_label, control_label, tint).on_click(cx.listener(|shell, _, _, cx| {
                shell.views.browser_control = !shell.views.browser_control;
                cx.notify();
            })),
        )
        .child(tool("Stop browser", "Stop browser", theme::lava()))
        .into_any_element()
}

pub fn browser(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let members = crew(shell);
    let worker = members
        .iter()
        .find(|crew| crew.state == CrewState::Working)
        .or_else(|| members.first());
    let mut parts = match worker {
        Some(crew) => record_head(shell, crew, BROWSER_TAB, "Built-in browser", cx),
        None => vec![title("Browser", "Built-in browser"), close(cx)],
    };
    let held = shell.views.browser_control;
    parts.push(browser_chrome(held, cx));
    parts.push(
        div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .mx(px(16.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(if held {
                theme::violet()
            } else {
                theme::hairline()
            })
            .bg(theme::void())
            .child(page_picture(worker))
            .into_any_element(),
    );
    let status = if held {
        "You have the pointer".to_owned()
    } else {
        worker.map_or_else(
            || "No crewmate is browsing".to_owned(),
            |crew| format!("{} is checking the page", crew.provider.name()),
        )
    };
    parts.push(
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(16.0))
            .py(px(10.0))
            .child(
                button(
                    "browser-return",
                    labelled("Back to the card", &Command::Dismiss.keycap()),
                )
                .h(px(30.0))
                .px(px(12.0))
                .text_size(size_of(12.5))
                .border_1()
                .border_color(theme::hairline())
                .child("Back to the card")
                .child(keycap(Command::Dismiss.keycap()))
                .on_click(cx.listener(|shell, _, window, cx| shell.dismiss(window, cx))),
            )
            .child(
                control("browser-status", Role::Status, status.clone())
                    .text_size(size_of(12.0))
                    .text_color(theme::muted())
                    .child(status),
            )
            .into_any_element(),
    );
    frame(parts)
}

fn spot(index: usize, total: usize) -> (f32, f32) {
    let step = u16::try_from(index).unwrap_or(0);
    let count = u16::try_from(total.max(1)).unwrap_or(1);
    let angle = TAU * f32::from(step) / f32::from(count) + 0.4;
    let reach = if index.is_multiple_of(2) { 1.0 } else { 0.75 };
    (
        300.0 + 210.0 * reach * angle.cos(),
        210.0 + 150.0 * reach * angle.sin(),
    )
}

fn graph(purpose: &str, members: &[Crewmate]) -> AnyElement {
    let total = members.len();
    let spots: Vec<_> = (0..total).map(|index| spot(index, total)).collect();
    let lines = spots.clone();
    let wires = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let dim = Brush::solid(bounds.origin, 1.0, theme::hairline_strong());
            let lit = Brush::solid(bounds.origin, 1.2, theme::accent().opacity(0.7));
            for (index, spot) in lines.iter().enumerate() {
                lit.polyline(&[(300.0, 210.0), *spot], false, window);
                if let Some(next) = lines.get((index + 1) % lines.len()) {
                    dim.polyline(&[*spot, *next], false, window);
                }
                dim.circle(*spot, 4.0, window);
            }
            Brush::solid(bounds.origin, 1.0, theme::accent()).disc((300.0, 210.0), 7.0, window);
        },
    )
    .absolute()
    .size_full();
    let labels = members.iter().zip(spots).map(|(crew, (x, y))| {
        div()
            .absolute()
            .left(px(x + 8.0))
            .top(px(y - 8.0))
            .max_w(px(150.0))
            .truncate()
            .text_size(size_of(11.5))
            .text_color(theme::muted())
            .child(crew.title.clone())
    });
    control("graph", Role::Image, "Knowledge graph")
        .relative()
        .w(px(600.0))
        .h(px(420.0))
        .child(wires)
        .children(labels)
        .child(
            div()
                .absolute()
                .left(px(312.0))
                .top(px(198.0))
                .max_w(px(180.0))
                .truncate()
                .text_size(size_of(12.0))
                .child(purpose.to_owned()),
        )
        .into_any_element()
}

fn inspector(name: &str, purpose: &str, members: &[Crewmate]) -> AnyElement {
    let numbers = [
        ("Sources", members.len()),
        (
            "Used",
            members.iter().filter(|crew| crew.steps_done > 0).count(),
        ),
        ("Links", members.len()),
    ]
    .map(|(label, value)| {
        div()
            .flex_1()
            .p(px(8.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme::hairline())
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(heading(label))
            .child(mono(value.to_string(), 16.0))
    });
    control("inspector", Role::Group, "Inspector")
        .w(px(300.0))
        .flex_none()
        .h_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .p(px(16.0))
        .border_l_1()
        .border_color(theme::hairline())
        .child(heading("Direction"))
        .child(
            control("direction", Role::Label, format!("Direction: {purpose}"))
                .text_size(size_of(16.0))
                .child(purpose.to_owned()),
        )
        .child(mono(format!("{name} · {} links", members.len()), 11.0).text_color(theme::quiet()))
        .child(
            div().flex().gap(px(4.0)).children(
                ["Overview", "Evidence", "History", "Used in"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, tab)| chip(tab, tab.to_owned(), index == 0).px(px(5.0))),
            ),
        )
        .child(div().flex().gap(px(6.0)).children(numbers))
        .child(div().flex_1())
        .child(
            button(
                "ask-about",
                labelled("Ask about this", &keycap_for("enter")),
            )
            .h(px(32.0))
            .text_size(size_of(12.5))
            .border_1()
            .border_color(theme::accent())
            .bg(theme::accent_wash())
            .child("Ask about this")
            .child(keycap(keycap_for("enter"))),
        )
        .into_any_element()
}

fn graph_side(purpose: &str, members: &[Crewmate]) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .child(graph(purpose, members))
        .child(
            div()
                .w_full()
                .flex()
                .justify_between()
                .px(px(14.0))
                .child(
                    button("reset-view", labelled("Reset view", "0"))
                        .h(px(28.0))
                        .px(px(10.0))
                        .text_size(size_of(12.5))
                        .border_1()
                        .border_color(theme::hairline())
                        .child("Reset view")
                        .child(keycap("0")),
                )
                .child(
                    div()
                        .text_size(size_of(11.5))
                        .text_color(theme::quiet())
                        .child("Drag to turn · scroll to zoom"),
                ),
        )
        .into_any_element()
}

pub fn knowledge(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let mate = shell.workspace.first_mate(shell.session.active());
    let purpose = mate.map_or_else(String::new, |mate| mate.purpose.clone());
    let name = mate.map_or_else(String::new, |mate| mate.name.clone());
    let members = crew(shell);
    let tabs = ["Directions", "Graph", "Concepts", "Findings"]
        .into_iter()
        .enumerate()
        .map(|(index, tab)| {
            chip(tab, tab.to_owned(), index == 1).child(keycap((index + 1).to_string()))
        });
    let header = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .p(px(14.0))
        .border_b_1()
        .border_color(theme::hairline())
        .child(title("Knowledge", "Project knowledge"))
        .child(
            mono(format!("1 direction · {} tasks", members.len()), 11.0).text_color(theme::quiet()),
        )
        .child(div().flex_1())
        .children(tabs)
        .child(chip("knowledge-find", "Find".to_owned(), false).child(keycap("/")))
        .child(chip("knowledge-project", name.clone(), false))
        .child(close(cx))
        .into_any_element();
    let body = div()
        .flex_1()
        .min_h_0()
        .flex()
        .child(graph_side(&purpose, &members))
        .child(inspector(&name, &purpose, &members))
        .into_any_element();
    frame(vec![header, body])
}

fn picture(name: &str) -> gpui::Div {
    let rows = [
        "Contract version matches",
        "Notes list every change",
        "Docs page named",
    ];
    let card = div()
        .w(relative(0.5))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .p(px(18.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::raised())
        .child(skeleton(0.6))
        .children(rows.into_iter().map(|row| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().size(px(7.0)).rounded_full().bg(theme::accent()))
                .child(mono(row, 11.0).text_color(theme::muted()))
        }));
    let body = if std::path::Path::new(name)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
    {
        card
    } else {
        div()
            .w(relative(0.6))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children([0.9, 0.7, 0.8, 0.4, 0.6].map(skeleton))
    };
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(body)
}

fn viewer_button(label: String, text: &str, cap: Option<&str>) -> gpui::Stateful<gpui::Div> {
    button(SharedString::from(format!("viewer-{text}")), label)
        .h(px(30.0))
        .px(px(10.0))
        .border_1()
        .border_color(theme::hairline())
        .text_size(size_of(12.5))
        .child(text.to_owned())
        .children(cap.map(|cap| keycap(cap.to_owned())))
}

fn viewer_top(
    shell: &Shell,
    index: usize,
    total: usize,
    name: &str,
    from: &str,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let zoom = format!("Zoom {}%", shell.zoom);
    let zoom_by = |delta: i16| {
        cx.listener(move |shell, _, _, cx| {
            shell.zoom = if delta == 0 {
                100
            } else {
                shell.zoom.saturating_add_signed(delta).clamp(25, 400)
            };
            cx.notify();
        })
    };
    let zoom_out = viewer_button("Zoom out, -".to_owned(), "−", None).on_click(zoom_by(-25));
    let zoom_in = viewer_button("Zoom in, +".to_owned(), "+", None).on_click(zoom_by(25));
    let fit = viewer_button(labelled("Fit", "0"), "Fit", Some("0")).on_click(zoom_by(0));
    let actual =
        viewer_button(labelled("Actual size", "1"), "Actual size", Some("1")).on_click(zoom_by(0));
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(52.0))
        .px(px(16.0))
        .border_b_1()
        .border_color(theme::hairline())
        .child(
            control("file-name", Role::Heading, "Picture viewer")
                .text_size(size_of(14.0))
                .child(name.to_owned()),
        )
        .child(mono(format!("{} / {}", index + 1, total), 11.0).text_color(theme::quiet()))
        .child(
            control("from-card", Role::Label, format!("From card {from}"))
                .text_size(size_of(12.0))
                .text_color(theme::quiet())
                .child(format!("From card {from}")),
        )
        .child(div().flex_1())
        .child(control("zoom", Role::Label, zoom).child(mono(format!("{}%", shell.zoom), 12.0)))
        .child(zoom_out)
        .child(zoom_in)
        .child(fit)
        .child(actual)
        .child(viewer_button("Save".to_owned(), "Save", None))
        .child(close(cx))
        .into_any_element()
}

fn strip_item(
    position: usize,
    index: usize,
    file: &str,
    cx: &mut Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    button(("strip", position), format!("Show {file}"))
        .flex_col()
        .gap(px(5.0))
        .w(px(110.0))
        .h(px(58.0))
        .p(px(8.0))
        .border_1()
        .border_color(if position == index {
            theme::accent()
        } else {
            theme::hairline()
        })
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(skeleton(0.5))
                .child(skeleton(0.9)),
        )
        .child(mono(file.to_owned(), 10.0).text_color(theme::quiet()))
        .on_click(cx.listener(move |shell, _, window, cx| {
            shell.show_stage(Stage::Viewer(position), window, cx);
        }))
}

pub fn viewer(shell: &Shell, index: usize, cx: &mut Context<Shell>) -> AnyElement {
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
    let top = viewer_top(shell, index, files.len(), &name, &from, cx);
    let arrow = |id: &'static str, label: &'static str, glyph: &'static str, delta: isize| {
        button(id, label)
            .flex_none()
            .size(px(36.0))
            .rounded_full()
            .border_1()
            .border_color(theme::hairline_strong())
            .child(glyph)
            .on_click(cx.listener(move |shell, _, window, cx| shell.move_item(delta, window, cx)))
    };
    let previous = arrow("previous-picture", "Previous picture", "←", -1);
    let next = arrow("next-picture", "Next picture", "→", 1);
    let shown = if missing {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme::muted())
            .child(label.clone())
    } else {
        picture(&name)
    };
    let stage = div()
        .flex_1()
        .min_h_0()
        .flex()
        .items_center()
        .gap(px(16.0))
        .px(px(16.0))
        .py(px(16.0))
        .child(previous)
        .child(
            control("media", Role::Image, label)
                .flex_1()
                .h_full()
                .overflow_hidden()
                .rounded(px(10.0))
                .border_1()
                .border_color(theme::hairline_strong())
                .bg(theme::surface())
                .child(shown),
        )
        .child(next);
    let strip: Vec<_> = files
        .iter()
        .enumerate()
        .map(|(position, file)| strip_item(position, index, file, cx))
        .collect();
    let legend = [("← →", "pictures"), ("+ -", "zoom"), ("Esc", "close")].map(|(cap, what)| {
        div()
            .flex()
            .gap(px(6.0))
            .text_size(size_of(11.5))
            .text_color(theme::quiet())
            .child(keycap(cap))
            .child(what)
    });
    div()
        .id("viewer")
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .occlude()
        .flex()
        .flex_col()
        .bg(theme::void())
        .child(top)
        .child(stage)
        .child(div().flex().justify_center().gap(px(8.0)).children(strip))
        .child(
            div()
                .flex()
                .justify_center()
                .gap(px(16.0))
                .py(px(10.0))
                .children(legend),
        )
        .into_any_element()
}
