use std::f32::consts::TAU;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, canvas, div, prelude::FluentBuilder, px, relative,
};

use super::boards::popup;
use super::common::mark;
use super::common::{button, control, dot, heading, icon, keycap, mono, size_of};
use super::draw::Brush;
use super::stage::{crew_pod, glow, state_color};
use super::views::{crew, group_count};
use super::{Frame, Shell};
use crate::card::StepState;
use crate::cues::Cue;
use crate::keys::{Command, keycap_for, labelled, primary_keystroke};
use crate::model::{CrewState, Crewmate};
use crate::pages::{Intent, SettingsTab};
use crate::session::{Overlay, Stage};
use crate::sources::RIGOR;
use crate::theme;

pub const BROWSER_TAB: usize = 6;
pub const BROWSER_ADDRESS: &str = "localhost:5173/cards";
const TABS: [&str; 7] = [
    "Info", "Timeline", "Cards", "Files", "Activity", "Crewmate", "Browser",
];

fn close(cx: &mut Context<Shell>) -> AnyElement {
    button("close-stage", Command::Dismiss.accessible_label())
        .p(px(4.0))
        .child(icon("close", 14.0, theme::muted()))
        .on_click(cx.listener(|shell, _, window, cx| shell.dismiss(window, cx)))
        .into_any_element()
}

fn frame(children: Vec<AnyElement>) -> AnyElement {
    sized_frame(false, children)
}

fn sized_frame(expanded: bool, children: Vec<AnyElement>) -> AnyElement {
    div()
        .size_full()
        .p(px(20.0))
        .flex()
        .justify_center()
        .child(
            div()
                .w_full()
                .when(!expanded, |frame| frame.max_w(px(1000.0)))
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
    chip_as(id, text.clone(), text, current)
}

fn chip_as(
    id: SharedString,
    label: String,
    text: String,
    current: bool,
) -> gpui::Stateful<gpui::Div> {
    button(id, label)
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
    orbist_trace::skip!("Pure sentence-case state label");
    match state {
        CrewState::Queued => tr!("Queued"),
        CrewState::Blocked => tr!("Blocked"),
        CrewState::Working => tr!("Working"),
        CrewState::Asking => tr!("Asking"),
        CrewState::Failed => tr!("Failed"),
        CrewState::Landed => tr!("Landed"),
    }
}

fn word(state: CrewState) -> &'static str {
    orbist_trace::skip!("Pure lowercase state word");
    match state {
        CrewState::Queued => tr!("queued"),
        CrewState::Blocked => tr!("blocked"),
        CrewState::Working => tr!("working"),
        CrewState::Asking => tr!("asking"),
        CrewState::Failed => tr!("failed"),
        CrewState::Landed => tr!("landed"),
    }
}

fn tile(crew: &Crewmate, height: f32, cx: &mut Context<Shell>) -> AnyElement {
    let key = crew.key.clone();
    button(
        SharedString::from(format!("board-{}", crew.key)),
        tr!("Open task {a0} {a1}", a0 = crew.key, a1 = crew.title),
    )
    .justify_start()
    .gap(px(10.0))
    .min_h(px(height))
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
                crew.size.diameter().min(height - 10.0),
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
        let owner = shell
            .workspace
            .first_mates()
            .iter()
            .find(|mate| mate.crew.iter().any(|crew| crew.key == key))
            .map(|mate| mate.id.clone());
        if let Some(owner) = owner.filter(|owner| shell.session.active() != *owner) {
            shell.activate(&owner, window, cx);
        }
        shell.show_stage(Stage::Record(key.clone()), window, cx);
    }))
    .into_any_element()
}

fn board_members(shell: &Shell) -> Vec<Crewmate> {
    if shell.views.board.all {
        shell
            .workspace
            .first_mates()
            .iter()
            .flat_map(|mate| mate.crew.clone())
            .collect()
    } else {
        crew(shell)
    }
}

fn board_filtered(shell: &Shell, members: &[Crewmate]) -> Vec<Crewmate> {
    let Some(wanted) = &shell.views.board.tag else {
        return members.to_vec();
    };
    members
        .iter()
        .filter(|crew| {
            let tags = shell.workspace.task_tags(&crew.key);
            if wanted.is_empty() {
                tags.is_empty()
            } else {
                tags.contains(wanted)
            }
        })
        .cloned()
        .collect()
}

fn tags_of(shell: &Shell, members: &[Crewmate]) -> Vec<String> {
    let mut tags: Vec<String> = members
        .iter()
        .flat_map(|crew| shell.workspace.task_tags(&crew.key))
        .collect();
    tags.sort();
    tags.dedup();
    tags
}

fn project_chips(shell: &Shell, cx: &mut Context<Shell>) -> Vec<gpui::Stateful<gpui::Div>> {
    let all = chip_as(
        "board-all".into(),
        tr!("All projects").to_owned(),
        tr!("All").to_owned(),
        shell.views.board.all,
    )
    .on_click(cx.listener(|shell, _, _, cx| {
        shell.views.board.all = true;
        cx.notify();
    }));
    let projects = shell.workspace.first_mates().iter().map(|mate| {
        let current = !shell.views.board.all && shell.session.active() == mate.id;
        let id = mate.id.clone();
        chip(
            tr!("Project {a0}", a0 = mate.name),
            format!("{} {}", mate.name, mate.crew.len()),
            current,
        )
        .on_click(cx.listener(move |shell, _, window, cx| {
            shell.views.board.all = false;
            shell.activate(&id, window, cx);
            shell.show_stage(Stage::Board, window, cx);
        }))
    });
    std::iter::once(all).chain(projects).collect()
}

fn tag_row(shell: &Shell, members: &[Crewmate], cx: &mut Context<Shell>) -> AnyElement {
    let choice = |label: String, text: String, wanted: Option<String>| {
        let current = shell.views.board.tag == wanted;
        chip_as(label.clone().into(), label, text, current).on_click(cx.listener(
            move |shell, _, _, cx| {
                shell.views.board.tag.clone_from(&wanted);
                cx.notify();
            },
        ))
    };
    let mut chips = vec![choice(
        tr!("All tags").to_owned(),
        tr!("All tags").to_owned(),
        None,
    )];
    chips.extend(
        tags_of(shell, members)
            .into_iter()
            .map(|tag| choice(tr!("Tag {tag}", tag = tag), tag.clone(), Some(tag))),
    );
    chips.push(choice(
        tr!("No tag").to_owned(),
        tr!("No tag").to_owned(),
        Some(String::new()),
    ));
    div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .child(heading(tr!("Tags")))
        .children(chips)
        .into_any_element()
}

fn view_tabs(shell: &Shell, members: &[Crewmate], cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Render board counts from the active snapshot");
    let backlog = members
        .iter()
        .filter(|crew| shell.workspace.backlogged(&crew.key))
        .count();
    let done = members
        .iter()
        .filter(|crew| {
            crew.state == CrewState::Landed && shell.workspace.recent_completion(&crew.key)
        })
        .count();
    let views = [
        (tr!("Board"), Some(members.len())),
        (tr!("Backlog"), Some(backlog)),
        (tr!("Done · 7d"), Some(done)),
        (tr!("By tag"), None),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (name, count))| {
        chip(name, name.to_owned(), shell.views.board.view == index)
            .children(count.map(|count| mono(count.to_string(), 10.5).text_color(theme::quiet())))
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.views.board.view = index;
                cx.notify();
            }))
    });
    div().flex().gap(px(6.0)).children(views).into_any_element()
}

fn board_header(shell: &Shell, members: &[Crewmate], cx: &mut Context<Shell>) -> AnyElement {
    let total = members.len();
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
                .child(title(tr!("Tasks"), tr!("Task board")))
                .child(mono(tr!("{total} tasks", total = total), 11.5).text_color(theme::quiet()))
                .children(project_chips(shell, cx))
                .child(div().flex_1())
                .child(
                    control("board-find", Role::SearchInput, tr!("Find, /"))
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
                                .child(tr!("Find")),
                        )
                        .child(keycap("/")),
                )
                .child(close(cx)),
        )
        .child(tag_row(shell, members, cx))
        .child(view_tabs(shell, members, cx))
        .into_any_element()
}

fn waiting_band(members: &[Crewmate], cx: &mut Context<Shell>) -> AnyElement {
    let waiting: Vec<_> = members
        .iter()
        .filter(|crew| matches!(crew.state, CrewState::Asking | CrewState::Failed))
        .collect();
    div()
        .mx(px(16.0))
        .p(px(10.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme::accent().opacity(0.35))
        .bg(theme::accent_wash())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    control(
                        "board-waiting",
                        Role::Heading,
                        format!("{}: {}", tr!("Waiting"), waiting.len()),
                    )
                    .flex()
                    .gap(px(6.0))
                    .text_size(size_of(10.5))
                    .text_color(theme::accent())
                    .child(tr!("Waiting on you").to_uppercase())
                    .child(mono(waiting.len().to_string(), 10.5).text_color(theme::quiet())),
                )
                .child(
                    chip_as(
                        "show-all".into(),
                        labelled(tr!("Show all"), tr!("W")),
                        tr!("Show all").to_owned(),
                        false,
                    )
                    .gap(px(6.0))
                    .child(keycap(tr!("W")))
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.open_overlay(Overlay::Cards, window, cx);
                    })),
                ),
        )
        .child(
            div().flex().gap(px(8.0)).children(
                waiting
                    .iter()
                    .map(|crew| div().flex_1().min_w_0().child(tile(crew, 52.0, cx))),
            ),
        )
        .into_any_element()
}

fn column(
    name: &str,
    shown: &str,
    state: CrewState,
    members: Vec<&Crewmate>,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let count = members.len();
    let tiles: Vec<_> = members
        .into_iter()
        .map(|crew| tile(crew, 62.0, cx))
        .collect();
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(dot(state_color(state), 6.0))
                .child(group_count("board", name, shown, count)),
        )
        .children(tiles)
        .into_any_element()
}

fn board_columns(shell: &Shell, members: &[Crewmate], cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Pure task board column layout");
    let backlogged = |crew: &&Crewmate| shell.workspace.backlogged(&crew.key);
    let inside = |state: CrewState| members.iter().filter(move |crew| crew.state == state);
    let queued_or_blocked = || {
        members
            .iter()
            .filter(|crew| matches!(crew.state, CrewState::Queued | CrewState::Blocked))
    };
    let backlog = || queued_or_blocked().filter(backlogged).collect();
    let columns: Vec<AnyElement> = match shell.views.board.view {
        1 => vec![column(
            tr!("Backlog"),
            tr!("Backlog"),
            CrewState::Queued,
            backlog(),
            cx,
        )],
        2 => vec![column(
            tr!("Done"),
            tr!("Done · 7d"),
            CrewState::Landed,
            inside(CrewState::Landed)
                .filter(|crew| shell.workspace.recent_completion(&crew.key))
                .collect(),
            cx,
        )],
        3 => tags_of(shell, members)
            .into_iter()
            .map(|tag| {
                let tagged = members
                    .iter()
                    .filter(|crew| shell.workspace.task_tags(&crew.key).contains(&tag))
                    .collect();
                column(&tag, &tag, CrewState::Queued, tagged, cx)
            })
            .collect(),
        _ => vec![
            column(
                tr!("Backlog"),
                tr!("Backlog"),
                CrewState::Queued,
                backlog(),
                cx,
            ),
            column(
                tr!("Queued"),
                tr!("Queued"),
                CrewState::Queued,
                queued_or_blocked()
                    .filter(|crew| !backlogged(crew))
                    .collect(),
                cx,
            ),
            column(
                tr!("Working"),
                tr!("Working"),
                CrewState::Working,
                inside(CrewState::Working).collect(),
                cx,
            ),
        ],
    };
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
    let everyone = board_members(shell);
    let members = board_filtered(shell, &everyone);
    let header = board_header(shell, &everyone, cx);
    let band = waiting_band(&members, cx);
    let body = board_columns(shell, &members, cx);
    let footer = div()
        .flex()
        .justify_between()
        .px(px(16.0))
        .py(px(10.0))
        .border_t_1()
        .border_color(theme::hairline())
        .child(
            chip(tr!("Dropped"), tr!("Dropped · 0").to_owned(), false).child(icon(
                "trash",
                12.0,
                theme::muted(),
            )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(icon("prev", 13.0, theme::idle()))
                .child(
                    mono(tr!("1-{a0} of {a0}", a0 = members.len()), 11.5)
                        .text_color(theme::quiet()),
                )
                .child(icon("next", 13.0, theme::idle())),
        )
        .into_any_element();
    frame(vec![header, band, body, footer])
}

fn state_pill(crew: &Crewmate) -> AnyElement {
    let color = state_color(crew.state);
    control(
        "state-pill",
        Role::Label,
        tr!("State {a0}", a0 = word(crew.state)),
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
    .child(
        div()
            .flex_none()
            .text_color(color)
            .child(sentence(crew.state)),
    )
    .child(
        div()
            .truncate()
            .text_color(theme::muted())
            .child(crew.note.clone()),
    )
    .into_any_element()
}

fn expand(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let name = if shell.views.frame == Frame::Expanded {
        tr!("Shrink")
    } else {
        tr!("Expand")
    };
    button("expand-stage", name)
        .size(px(28.0))
        .child(icon("max", 14.0, theme::muted()))
        .on_click(cx.listener(|shell, _, _, cx| {
            shell.views.frame = match shell.views.frame {
                Frame::Fitted => Frame::Expanded,
                Frame::Expanded => Frame::Fitted,
            };
            cx.notify();
        }))
        .into_any_element()
}

fn record_head(
    shell: &Shell,
    crew: &Crewmate,
    selected: usize,
    label: &'static str,
    cx: &mut Context<Shell>,
) -> Vec<AnyElement> {
    orbist_trace::skip!("Render task tabs without exposing page addresses");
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
        .child(expand(shell, cx))
        .child(close(cx))
        .into_any_element();
    let key = crew.key.clone();
    let tabs = TABS.into_iter().enumerate().map(|(index, name)| {
        let number = (index + 1).to_string();
        let key = key.clone();
        let text = if index == BROWSER_TAB && shell.sources().browser_fixture() {
            tr!("{a0} · localhost:5173", a0 = crate::locale::shown(name))
        } else {
            crate::locale::shown(name).to_owned()
        };
        chip(name, text, index == selected)
            .aria_label(labelled(name, &number))
            .debug_selector({
                let label = labelled(name, &number);
                move || label
            })
            .children((name == "Files" && !crew.files.is_empty()).then(|| {
                mono(
                    crew.files.split(' ').next().unwrap_or_default().to_owned(),
                    10.5,
                )
                .text_color(theme::quiet())
            }))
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

fn project_choice(shell: &Shell, delivery: bool) -> String {
    orbist_trace::skip!("Read-only stage projection of project choices");
    let name = shell
        .workspace
        .first_mate(shell.session.active())
        .map(|mate| mate.name.clone());
    shell
        .sources()
        .projects()
        .into_iter()
        .find(|project| {
            name.as_deref()
                .is_some_and(|name| name.eq_ignore_ascii_case(&project.project.name))
        })
        .and_then(|project| {
            if delivery {
                crate::sources::DELIVERIES.get(project.delivery).copied()
            } else {
                RIGOR.get(project.rigor).copied()
            }
        })
        .map_or_else(
            || "—".to_owned(),
            |rigor| crate::locale::shown(rigor).to_owned(),
        )
}

fn spend_of(shell: &Shell, key: &str) -> String {
    shell
        .sources()
        .usage(30, 0)
        .recent
        .into_iter()
        .find(|spend| spend.key == key)
        .map_or_else(|| "—".to_owned(), |spend| spend.amount.tokens)
}

fn budget_of(shell: &Shell, key: &str) -> Option<String> {
    let (tools, limit, held) = shell.workspace.tool_budget(key)?;
    Some(if held {
        tr!(
            "{tools} of {limit}, held, {excess} over",
            tools = tools,
            limit = limit,
            excess = tools.saturating_sub(limit)
        )
    } else {
        tr!("{tools} of {limit}", tools = tools, limit = limit)
    })
}

fn checkpoint_time(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
        .map_or_else(
            || "—".to_owned(),
            |at| at.strftime(tr!("%F %TZ")).to_string(),
        )
}

fn delay(ms: u64) -> String {
    if ms >= 1000 && ms.is_multiple_of(1000) {
        tr!("{seconds} s", seconds = ms / 1000)
    } else {
        tr!("{ms} ms", ms = ms)
    }
}

fn recovery_cells(
    record: &orbist_protocol::RecoveryView,
) -> Vec<(&'static str, &'static str, String)> {
    let mut cells = vec![
        (
            "clock",
            tr!("Last checkpoint"),
            record
                .confirmed_at
                .map_or_else(|| tr!("None yet").to_owned(), checkpoint_time),
        ),
        (
            "pulse",
            tr!("Capture lag"),
            record.lag_ms.map_or_else(|| "—".to_owned(), delay),
        ),
        ("activity", tr!("Missed targets"), record.misses.to_string()),
    ];
    if record.behind_ms > 0 {
        cells.push(("clock", tr!("Unsent edits"), delay(record.behind_ms)));
    }
    if let Some(at) = record.restored_from {
        cells.push(("refresh", tr!("Restored from"), checkpoint_time(at)));
    }
    cells
}

fn model_switch(cx: &mut Context<Shell>) -> impl IntoElement {
    button("change-model", tr!("Change the model"))
        .ml_auto()
        .size(px(24.0))
        .child(icon("down", 12.0, theme::quiet()))
        .on_click(cx.listener(|shell, _, window, cx| {
            shell.open_overlay(Overlay::Settings, window, cx);
            shell.run_setting(&Intent::Open(SettingsTab::Models), window, cx);
        }))
}

fn restore_button(
    shell: &Shell,
    crew: &Crewmate,
    cx: &mut Context<Shell>,
) -> Option<impl IntoElement + use<>> {
    orbist_trace::skip!("The workspace records restore requests on click");
    shell
        .workspace
        .recovery(&crew.key)
        .and_then(|record| record.confirmed_at)
        .filter(|_| matches!(crew.state, CrewState::Failed | CrewState::Landed))
        .map(|at| {
            let task = crew.key.clone();
            let label = tr!("Restore checkpoint to a separate folder");
            button("restore-checkpoint", label)
                .p(px(10.0))
                .child(mono(label, 12.0))
                .on_click(cx.listener(move |shell, _, window, cx| {
                    if shell.workspace.restore_checkpoint(&task, at).is_ok() {
                        shell.open_overlay(Overlay::Cards, window, cx);
                    }
                }))
        })
}

fn facts(shell: &Shell, crew: &Crewmate, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!(
        "Task facts render read-only values, restore requests are traced by the workspace"
    );
    let restore = restore_button(shell, crew, cx);
    let target = shell
        .workspace
        .first_mate(shell.session.active())
        .and_then(|mate| mate.branch.clone())
        .unwrap_or_else(|| tr!("none").to_owned());
    let cells = [
        (
            "intelligence",
            tr!("Model"),
            crew.provider.name().to_owned(),
        ),
        ("usage", tr!("Spend"), spend_of(shell, &crew.key)),
        ("shield", tr!("Rigor"), project_choice(shell, false)),
        (
            "tag",
            tr!("Tags"),
            Some(shell.workspace.task_tags(&crew.key).join(", "))
                .filter(|tags| !tags.is_empty())
                .unwrap_or_else(|| tr!("none").to_owned()),
        ),
        (
            "knowledge",
            tr!("Knowledge used"),
            tr!("{a0} notes", a0 = shell.workspace.knowledge_used(&crew.key)),
        ),
        (
            "branch",
            tr!("Branch"),
            format!("{}-work", crew.key.to_lowercase()),
        ),
        ("projects", tr!("Delivery"), project_choice(shell, true)),
        ("monitor", tr!("Runs on"), crew.machine.clone()),
        ("branch", tr!("Goes into"), target),
    ]
    .into_iter()
    .chain(
        (!crew.dependencies.is_empty())
            .then(|| ("branch", tr!("Depends on"), crew.dependencies.join(", "))),
    )
    .chain(
        crew.copy_path
            .as_ref()
            .filter(|path| !path.is_empty())
            .map(|path| ("folder", tr!("Working copy"), path.clone())),
    )
    .chain(budget_of(shell, &crew.key).map(|value| ("intelligence", tr!("Tools"), value)))
    .chain(
        shell
            .workspace
            .recovery(&crew.key)
            .into_iter()
            .flat_map(recovery_cells),
    )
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
            .children((name == tr!("Model")).then(|| model_switch(cx)))
    })
    .collect::<Vec<_>>();
    div()
        .flex()
        .flex_wrap()
        .rounded(px(10.0))
        .bg(theme::surface())
        .children(cells)
        .children(restore)
        .into_any_element()
}

fn plan(crew: &Crewmate) -> AnyElement {
    orbist_trace::skip!("Pure plan step strip rendering from real engine steps");
    let steps_done = crew
        .steps
        .iter()
        .filter(|step| step.state == StepState::Done)
        .count();
    let steps_total = crew.steps.len();
    let steps = crew.steps.iter().map(|step| {
        let state = step.state;
        let (fill, text) = match state {
            StepState::Done => (theme::accent(), theme::text()),
            StepState::Current => (theme::ember(), theme::text()),
            StepState::Waiting => (theme::track(), theme::quiet()),
            StepState::Failed => (theme::lava(), theme::lava()),
        };
        let label = if step.parents.is_empty() {
            step.title.clone()
        } else {
            format!("{} ({})", step.title, step.parents.join(", "))
        };
        control(
            SharedString::from(format!("plan-step-{}", step.id)),
            Role::Label,
            label,
        )
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(div().h(px(4.0)).rounded(px(2.0)).bg(fill))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(mark(
                    Cue::step(state),
                    if state == StepState::Waiting {
                        theme::quiet()
                    } else {
                        fill
                    },
                    7.0,
                ))
                .child(
                    div()
                        .truncate()
                        .text_size(size_of(11.5))
                        .text_color(text)
                        .child(step.title.clone()),
                ),
        )
    });
    let summary = if steps_total == 0 {
        tr!("No plan steps").to_owned()
    } else {
        tr!("{a0} of {a1} done", a0 = steps_done, a1 = steps_total)
    };
    control("plan", Role::Group, tr!("Plan"))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .child(heading(tr!("Plan")))
                .child(mono(summary, 11.5).text_color(theme::quiet())),
        )
        .child(div().flex().gap(px(4.0)).children(steps))
        .into_any_element()
}

fn verification_trace(trace: &orbist_protocol::TaskTraceView) -> AnyElement {
    orbist_trace::skip!("Renders outcome-to-criteria-to-evidence links for a task");
    let criteria: Vec<_> = trace
        .criteria
        .iter()
        .map(|item| {
            div()
                .text_size(size_of(12.0))
                .text_color(theme::muted())
                .child(format!("• {item}"))
                .into_any_element()
        })
        .collect();
    let evidence: Vec<_> = trace
        .evidence
        .iter()
        .map(|item| {
            mono(format!("✓ {item}"), 11.5)
                .text_color(theme::accent())
                .into_any_element()
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .p(px(12.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme::hairline())
        .child(heading(tr!("Verification trace")))
        .children((!trace.outcome.is_empty()).then(|| {
            div()
                .text_size(size_of(12.5))
                .child(tr!("Outcome: {a0}", a0 = trace.outcome))
        }))
        .children(criteria)
        .children(evidence)
        .into_any_element()
}

fn tab_body(
    shell: &Shell,
    crew: &Crewmate,
    tab: usize,
    cx: &mut Context<Shell>,
) -> Vec<AnyElement> {
    orbist_trace::skip!("Renders the selected Record stage tab body from projected state");
    if tab == 0 {
        let mut items = vec![
            facts(shell, crew, cx),
            plan(crew),
            div()
                .text_size(size_of(13.0))
                .text_color(theme::muted())
                .child(crew.note.clone())
                .into_any_element(),
        ];
        if let Some(trace) = shell.workspace.task_trace(&crew.key) {
            items.push(verification_trace(trace));
        }
        return items;
    }
    let name = TABS.get(tab).copied().unwrap_or("Info");
    let text = match name {
        "Timeline" => tr!(
            "Started {a0} ago on {a1}",
            a0 = crew.elapsed,
            a1 = crew.machine
        ),
        "Files" => {
            if crew.files.is_empty()
                && let Some(path) = crew.copy_path.as_deref().filter(|path| !path.is_empty())
            {
                tr!("Working copy: {a0}", a0 = path)
            } else {
                tr!("{a0} changed", a0 = crew.files)
            }
        }
        "Crewmate" => tr!(
            "{a0}, size {a1}",
            a0 = crew.provider.name(),
            a1 = crew.size.letter()
        ),
        _ => crew.note.clone(),
    };
    vec![
        control("tab-heading", Role::Heading, crate::locale::shown(name))
            .child(heading(crate::locale::shown(name)))
            .into_any_element(),
        div()
            .text_size(size_of(13.0))
            .text_color(theme::muted())
            .child(text)
            .into_any_element(),
    ]
}

fn steer_composer(shell: &Shell, key: &str, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Read-only composer with private draft text");

    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(16.))
        .py(px(8.))
        .child(
            control("steer-input", Role::Group, tr!("Message to crewmate"))
                .flex_1()
                .min_w_0()
                .child(gpui_component::input::Input::new(&shell.steering)),
        )
        .children(
            shell
                .workspace
                .steer_status(key)
                .map(|status| control("steer-status", Role::Label, status).child(status)),
        )
        .child(
            button("steer", tr!("Steer"))
                .px(px(12.))
                .h(px(30.))
                .bg(theme::accent_wash())
                .child(tr!("Steer"))
                .on_click(cx.listener(|shell, _, window, cx| shell.send_steer(window, cx))),
        )
        .into_any_element()
}

pub fn record(shell: &Shell, key: &str, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Record rendering reads delivery state without logging drafts");
    let Some(crew) = crew(shell).into_iter().find(|crew| crew.key == key) else {
        return frame(vec![
            title(tr!("Task"), tr!("Task record")),
            div()
                .child(tr!("This task is no longer here."))
                .into_any_element(),
            close(cx),
        ]);
    };
    let tab = shell.views.record_tab;
    let mut parts = record_head(shell, &crew, tab, tr!("Task record"), cx);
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
            .children(tab_body(shell, &crew, tab, cx))
            .into_any_element(),
    );
    if matches!(TABS.get(tab).copied(), Some("Info" | "Crewmate")) && shell.steer_target.is_some() {
        parts.push(steer_composer(shell, key, cx));
    }
    let action = crew.state.primary_action();
    parts.push(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme::hairline())
            .child(
                button("drop-task", tr!("Drop task"))
                    .h(px(30.0))
                    .text_size(size_of(12.5))
                    .px(px(12.0))
                    .border_1()
                    .border_color(theme::hairline())
                    .child(icon("trash", 13.0, theme::muted()))
                    .child(tr!("Drop task")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_center()
                    .text_size(size_of(12.5))
                    .text_color(theme::muted())
                    .child(tr!(
                        "{a0}, step {a1} of {a2}",
                        a0 = sentence(crew.state),
                        a1 = (crew.steps_done + 1).min(crew.steps_total),
                        a2 = crew.steps_total
                    )),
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

fn block(width: f32) -> gpui::Div {
    div()
        .h(px(10.0))
        .w(relative(width))
        .rounded(px(4.0))
        .bg(theme::hairline())
}

fn panel() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .p(px(16.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::surface())
}

fn pointed(crew: &Crewmate) -> gpui::Div {
    div()
        .absolute()
        .right(px(-30.0))
        .bottom(px(12.0))
        .w(px(92.0))
        .h(px(50.0))
        .child(
            gpui::svg()
                .absolute()
                .top_0()
                .left_0()
                .path(crew.provider.mark_path())
                .size(px(28.0))
                .text_color(theme::ember()),
        )
        .child(
            div()
                .absolute()
                .left(px(30.0))
                .bottom_0()
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(theme::ember().opacity(0.6))
                .bg(theme::ember().opacity(0.18))
                .child(mono(crew.provider.name(), 10.5).text_color(theme::ember())),
        )
}

fn page_picture(pointer: Option<&Crewmate>) -> gpui::Div {
    let tile = |lit: bool| {
        panel()
            .relative()
            .flex_1()
            .h(px(130.0))
            .child(block(0.5))
            .child(skeleton(0.9))
            .child(skeleton(0.4))
            .when(lit, |tile| {
                tile.border_color(theme::ember())
                    .shadow(glow(theme::ember().opacity(0.25), 16.0))
                    .child(
                        div()
                            .absolute()
                            .left(px(16.0))
                            .bottom(px(16.0))
                            .w(px(72.0))
                            .h(px(24.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme::ember().opacity(0.6)),
                    )
                    .children(pointer.map(pointed))
            })
    };
    let bar = div()
        .flex()
        .items_center()
        .gap(px(16.0))
        .px(px(20.0))
        .h(px(44.0))
        .flex_none()
        .border_b_1()
        .border_color(theme::hairline())
        .child(div().size(px(22.0)).rounded(px(5.0)).bg(theme::hover()))
        .child(div().w(px(90.0)).child(skeleton(1.0)))
        .children([(); 3].map(|()| div().w(px(56.0)).child(skeleton(1.0))))
        .child(div().flex_1())
        .child(div().size(px(28.0)).rounded_full().bg(theme::hover()));
    let side = div()
        .w(px(170.0))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .p(px(16.0))
        .border_r_1()
        .border_color(theme::hairline())
        .children([0.9, 0.7, 1.0, 0.6, 0.8].map(skeleton));
    let body = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .p(px(28.0))
        .child(
            div()
                .w(relative(0.3))
                .h(px(16.0))
                .rounded(px(4.0))
                .bg(theme::hairline()),
        )
        .child(skeleton(0.45))
        .child(
            div()
                .flex()
                .gap(px(16.0))
                .child(tile(false))
                .child(tile(true))
                .child(tile(false)),
        )
        .child(
            panel()
                .child(block(0.3))
                .child(skeleton(0.95))
                .child(skeleton(0.87))
                .child(skeleton(0.72)),
        );
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(bar)
        .child(div().flex_1().min_h_0().flex().child(side).child(body))
}

fn nav(label: &str, glyph: &str) -> gpui::Stateful<gpui::Div> {
    button(
        SharedString::from(format!("browser-{label}")),
        label.to_owned(),
    )
    .size(px(30.0))
    .child(icon(glyph, 14.0, theme::muted()))
}

fn tool(label: &str, glyph: &str, color: gpui::Hsla) -> gpui::Stateful<gpui::Div> {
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
    .gap(px(6.0))
    .child(icon(glyph, 13.0, color))
    .child(label.to_owned())
}

const MORE: &str = "browser-more";

fn more(open: bool, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Renders browser overflow menu items; clicks open URLs via opener");
    let items = [
        (tr!("Copy page address"), "copy", None),
        (
            tr!("Report a problem"),
            "alert",
            Some("https://github.com/datamonsterr/orbist/issues/new"),
        ),
        (
            tr!("Open over http"),
            "link",
            Some("http://localhost:5173/cards"),
        ),
    ];
    let list = open.then(|| {
        popup(
            items
                .into_iter()
                .enumerate()
                .map(|(index, (name, glyph, url))| {
                    button(("browser-item", index), name)
                        .justify_start()
                        .h(px(36.0))
                        .px(px(10.0))
                        .gap(px(10.0))
                        .child(icon(glyph, 14.0, theme::muted()))
                        .child(name)
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.pages.menu = None;
                            match url {
                                Some(url) => super::open_url(url, cx),
                                None => cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    BROWSER_ADDRESS.to_owned(),
                                )),
                            }
                            cx.notify();
                        }))
                        .into_any_element()
                }),
        )
    });
    div()
        .relative()
        .child(
            button("browser-more-toggle", tr!("More"))
                .size(px(30.0))
                .child(icon("dots", 14.0, theme::muted()))
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.pages.menu = match shell.pages.menu.take() {
                        Some(name) if name == MORE => None,
                        _ => Some(MORE.to_owned()),
                    };
                    cx.notify();
                })),
        )
        .children(list)
        .into_any_element()
}

fn browser_chrome(held: bool, menu: bool, cx: &mut Context<Shell>) -> AnyElement {
    let control_label = if held {
        tr!("Return control")
    } else {
        tr!("Take control")
    };
    let tint = if held { theme::violet() } else { theme::text() };
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(16.0))
        .py(px(8.0))
        .child(nav(tr!("Back"), "prev"))
        .child(nav(tr!("Forward"), "next"))
        .child(nav(tr!("Reload"), "refresh"))
        .child(
            control(
                "address",
                Role::Label,
                tr!("Address: localhost:5173/cards, not secure"),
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
            .child(mono(BROWSER_ADDRESS, 12.0))
            .child(
                div()
                    .text_size(size_of(11.5))
                    .text_color(theme::ember())
                    .child(tr!("Not secure")),
            )
            .child(div().flex_1())
            .child(keycap(keycap_for(&primary_keystroke("l")))),
        )
        .child(
            tool(control_label, "pointer", tint).on_click(cx.listener(|shell, _, _, cx| {
                shell.views.browser_control = !shell.views.browser_control;
                cx.notify();
            })),
        )
        .child(tool(tr!("Stop browser"), "stop", theme::lava()))
        .child(more(menu, cx))
        .into_any_element()
}

pub fn browser(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Private browser rendering never records DOM contents");
    if let Some(page) = &shell.browser_page {
        return live_browser(shell, page, cx);
    }
    let members = crew(shell);
    let worker = members
        .iter()
        .find(|crew| crew.state == CrewState::Working)
        .or_else(|| members.first());
    let mut parts = match worker {
        Some(crew) => record_head(shell, crew, BROWSER_TAB, tr!("Built-in browser"), cx),
        None => vec![title(tr!("Browser"), tr!("Built-in browser")), close(cx)],
    };
    let held = shell.views.browser_control;
    parts.push(browser_chrome(
        held,
        shell.pages.menu.as_deref() == Some(MORE),
        cx,
    ));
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
        tr!("You have the pointer").to_owned()
    } else {
        worker.map_or_else(
            || tr!("No crewmate is browsing").to_owned(),
            |crew| tr!("{a0} is checking the page", a0 = crew.provider.name()),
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
                    labelled(tr!("Back to the card"), &Command::Dismiss.keycap()),
                )
                .h(px(30.0))
                .px(px(12.0))
                .text_size(size_of(12.5))
                .border_1()
                .border_color(theme::hairline())
                .gap(px(6.0))
                .child(icon("prev", 12.0, theme::muted()))
                .child(tr!("Back to the card"))
                .child(keycap(Command::Dismiss.keycap()))
                .on_click(cx.listener(|shell, _, window, cx| shell.dismiss(window, cx))),
            )
            .child(
                control("browser-status", Role::Status, status.clone())
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(dot(theme::ember(), 6.0))
                    .text_size(size_of(12.0))
                    .text_color(theme::muted())
                    .child(status),
            )
            .into_any_element(),
    );
    sized_frame(shell.views.frame == Frame::Expanded, parts)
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
    orbist_trace::skip!("Draw only real project membership edges");
    let total = members.len();
    let spots: Vec<_> = (0..total).map(|index| spot(index, total)).collect();
    let lines = spots.clone();
    let wires = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let dim = Brush::solid(bounds.origin, 1.0, theme::hairline_strong());
            let lit = Brush::solid(bounds.origin, 1.2, theme::accent().opacity(0.7));
            for spot in &lines {
                lit.polyline(&[(300.0, 210.0), *spot], false, window);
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
    control("graph", Role::Image, tr!("Knowledge graph"))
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

fn filtered_nodes(
    nodes: &[orbist_protocol::KnowledgeNodeView],
    tab: usize,
) -> Vec<&orbist_protocol::KnowledgeNodeView> {
    orbist_trace::skip!("Filters live knowledge nodes by the selected stage tab");
    let kind = match tab {
        0 => Some(orbist_protocol::KnowledgeKind::Direction),
        2 => Some(orbist_protocol::KnowledgeKind::Reference),
        3 => Some(orbist_protocol::KnowledgeKind::Finding),
        _ => None,
    };
    nodes
        .iter()
        .filter(|node| kind.is_none_or(|wanted| node.kind == wanted))
        .collect()
}

fn live_graph(purpose: &str, nodes: &[&orbist_protocol::KnowledgeNodeView]) -> AnyElement {
    orbist_trace::skip!("Plots live knowledge nodes and connections in the stage canvas");
    let total = nodes.len();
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
    let labels = nodes.iter().zip(spots).map(|(node, (x, y))| {
        let color = if node.missing {
            theme::lava()
        } else {
            theme::muted()
        };
        div()
            .absolute()
            .left(px(x + 8.0))
            .top(px(y - 8.0))
            .max_w(px(160.0))
            .truncate()
            .text_size(size_of(11.5))
            .text_color(color)
            .child(node.text.clone())
    });
    control("graph", Role::Image, tr!("Knowledge graph"))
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

fn inspector_tabs() -> gpui::Div {
    div()
        .flex()
        .gap(px(4.0))
        .border_b_1()
        .border_color(theme::hairline())
        .children(
            [
                tr!("Overview"),
                tr!("Evidence"),
                tr!("History"),
                tr!("Used in"),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, tab)| {
                button(tab, tab)
                    .role(Role::Tab)
                    .aria_selected(index == 0)
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded_b_none()
                    .border_1()
                    .border_color(if index == 0 {
                        theme::hairline_strong()
                    } else {
                        theme::clear()
                    })
                    .when(index == 0, |tab| tab.bg(theme::raised()))
                    .text_size(size_of(12.0))
                    .text_color(if index == 0 {
                        theme::text()
                    } else {
                        theme::muted()
                    })
                    .child(tab)
            }),
        )
}

fn description(members: &[Crewmate]) -> gpui::Stateful<gpui::Div> {
    let titles: Vec<&str> = members
        .iter()
        .take(2)
        .map(|crew| crew.title.as_str())
        .collect();
    let text = tr!(
        "Served by {a0} tasks, among them {a1}.",
        a0 = members.len(),
        a1 = titles.join(" · ")
    );
    control("direction-about", Role::Label, text.clone())
        .text_size(size_of(12.5))
        .text_color(theme::muted())
        .child(text)
}

fn knowledge_node_rows(nodes: &[&orbist_protocol::KnowledgeNodeView]) -> Vec<AnyElement> {
    orbist_trace::skip!("Renders live knowledge nodes and missing-source badges");
    nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let suffix = if node.missing {
                tr!("{a0} · missing source", a0 = node.collection)
            } else {
                node.collection.clone()
            };
            control(("knowledge-node", index), Role::Label, node.text.clone())
                .flex()
                .flex_col()
                .gap(px(2.0))
                .p(px(6.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(if node.missing {
                    theme::lava().opacity(0.5)
                } else {
                    theme::hairline()
                })
                .child(div().text_size(size_of(12.0)).child(node.text.clone()))
                .child(mono(suffix, 10.5).text_color(if node.missing {
                    theme::lava()
                } else {
                    theme::quiet()
                }))
                .into_any_element()
        })
        .collect()
}

fn knowledge_collection_rows(
    collections: &[orbist_protocol::KnowledgeCollectionView],
    cx: &mut Context<Shell>,
) -> Vec<AnyElement> {
    orbist_trace::skip!("Renders toggleable knowledge collection rows");
    collections
        .iter()
        .map(|collection| {
            let col_name = collection.name.clone();
            let enabled = collection.enabled;
            let state_text = if enabled { "On" } else { "Off" };
            button(
                SharedString::from(format!("collection-{}", collection.name)),
                tr!(
                    "Collection {a0}: {a1}",
                    a0 = collection.name,
                    a1 = state_text
                ),
            )
            .justify_between()
            .h(px(26.0))
            .px(px(8.0))
            .border_1()
            .border_color(theme::hairline())
            .text_size(size_of(11.5))
            .child(collection.name.clone())
            .child(mono(state_text.to_owned(), 11.0))
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell
                    .workspace
                    .enable_knowledge_collection(&col_name, !enabled)
                    .ok();
                cx.notify();
            }))
            .into_any_element()
        })
        .collect()
}

fn inspector_numbers(
    members: &[Crewmate],
    nodes: &[&orbist_protocol::KnowledgeNodeView],
    source_count: usize,
) -> [gpui::Div; 3] {
    orbist_trace::skip!("Renders source, usage, and link counters for the knowledge inspector");
    [
        (tr!("Sources"), source_count.to_string()),
        (
            tr!("Used"),
            format!(
                "{}×",
                members.iter().filter(|crew| crew.steps_done > 0).count()
            ),
        ),
        (tr!("Links"), nodes.len().max(members.len()).to_string()),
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
            .child(mono(value, 16.0))
    })
}

fn inspector(
    name: &str,
    purpose: &str,
    members: &[Crewmate],
    nodes: &[&orbist_protocol::KnowledgeNodeView],
    collections: &[orbist_protocol::KnowledgeCollectionView],
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!(
        "Renders the knowledge inspector with live nodes, sources, and collections"
    );
    let source_count = if nodes.is_empty() {
        members.len()
    } else {
        nodes.len()
    };
    let numbers = inspector_numbers(members, nodes, source_count);
    let node_list = knowledge_node_rows(nodes);
    let collection_rows = knowledge_collection_rows(collections, cx);
    control("inspector", Role::Group, tr!("Inspector"))
        .w(px(300.0))
        .flex_none()
        .h_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .p(px(16.0))
        .border_l_1()
        .border_color(theme::hairline())
        .child(
            div()
                .text_size(size_of(11.0))
                .text_color(theme::accent())
                .child(tr!("DIRECTION")),
        )
        .child(
            control(
                "direction",
                Role::Label,
                tr!("Direction: {purpose}", purpose = purpose),
            )
            .text_size(size_of(16.0))
            .child(purpose.to_owned()),
        )
        .child(
            mono(
                tr!("{name} · {a0} links", name = name, a0 = source_count),
                11.0,
            )
            .text_color(theme::quiet()),
        )
        .child(inspector_tabs())
        .child(description(members))
        .child(div().flex().gap(px(6.0)).children(numbers))
        .children(
            (!node_list.is_empty())
                .then(|| div().flex().flex_col().gap(px(6.0)).children(node_list)),
        )
        .children((!collection_rows.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(heading(tr!("Collections")))
                .children(collection_rows)
        }))
        .child(div().flex_1())
        .child(
            button(
                "ask-about",
                labelled(tr!("Ask about this"), &keycap_for("enter")),
            )
            .h(px(32.0))
            .text_size(size_of(12.5))
            .border_1()
            .border_color(theme::accent())
            .bg(theme::accent_wash())
            .child(tr!("Ask about this"))
            .child(keycap(keycap_for("enter"))),
        )
        .into_any_element()
}

fn graph_side(
    purpose: &str,
    members: &[Crewmate],
    nodes: &[&orbist_protocol::KnowledgeNodeView],
) -> AnyElement {
    orbist_trace::skip!("Renders either live knowledge nodes or the crew purpose graph");
    let figure = if nodes.is_empty() {
        graph(purpose, members)
    } else {
        live_graph(purpose, nodes)
    };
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
        .child(figure)
        .child(
            div()
                .w_full()
                .flex()
                .justify_between()
                .px(px(14.0))
                .child(
                    button("reset-view", labelled(tr!("Reset view"), "0"))
                        .h(px(28.0))
                        .px(px(10.0))
                        .text_size(size_of(12.5))
                        .border_1()
                        .border_color(theme::hairline())
                        .child(icon("refresh", 13.0, theme::muted()))
                        .child(tr!("Reset view"))
                        .child(keycap("0")),
                )
                .child(
                    div()
                        .text_size(size_of(11.5))
                        .text_color(theme::quiet())
                        .child(tr!("Drag to turn · scroll to zoom")),
                ),
        )
        .into_any_element()
}

pub fn knowledge(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!(
        "Renders the Knowledge stage from live nodes, collections, and project purpose"
    );
    let mate = shell.workspace.first_mate(shell.session.active());
    let purpose = mate.map_or_else(String::new, |mate| mate.purpose.clone());
    let name = mate.map_or_else(String::new, |mate| mate.name.clone());
    let members = crew(shell);
    let all_nodes = shell.workspace.knowledge();
    let collections = shell.workspace.knowledge_collections();
    let selected_tab = shell.views.knowledge_tab;
    let shown_nodes = filtered_nodes(all_nodes, selected_tab);
    let tabs = [
        tr!("Directions"),
        tr!("Graph"),
        tr!("Concepts"),
        tr!("Findings"),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, tab)| {
        chip(tab, tab.to_owned(), index == selected_tab)
            .when(index != selected_tab, |tab| {
                tab.border_color(theme::clear())
            })
            .child(keycap((index + 1).to_string()))
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.views.knowledge_tab = index;
                cx.notify();
            }))
    });
    let tabs = div()
        .flex()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded_full()
        .border_1()
        .border_color(theme::hairline())
        .children(tabs);
    let find = button("knowledge-find", tr!("Find"))
        .role(Role::SearchInput)
        .justify_start()
        .w(px(180.0))
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .text_size(size_of(12.5))
        .text_color(theme::quiet())
        .child(icon("search", 13.0, theme::quiet()))
        .child(div().flex_1().child(tr!("Find")))
        .child(keycap("/"));
    let header = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .p(px(14.0))
        .border_b_1()
        .border_color(theme::hairline())
        .child(title(tr!("Knowledge"), tr!("Project knowledge")))
        .child(
            mono(tr!("1 direction · {a0} tasks", a0 = members.len()), 11.0)
                .text_color(theme::quiet()),
        )
        .child(div().flex_1())
        .child(tabs)
        .child(find)
        .child(
            chip("knowledge-project", name.clone(), false)
                .child(icon("folder", 13.0, theme::muted()))
                .child(icon("chevron-down", 12.0, theme::muted())),
        )
        .child(close(cx))
        .into_any_element();
    let body = div()
        .flex_1()
        .min_h_0()
        .flex()
        .child(graph_side(&purpose, &members, &shown_nodes))
        .child(inspector(
            &name,
            &purpose,
            &members,
            &shown_nodes,
            collections,
            cx,
        ))
        .into_any_element();
    frame(vec![header, body])
}

fn wire_bar(width: f32, height: f32) -> gpui::Div {
    div()
        .w(px(width))
        .h(px(height))
        .rounded_full()
        .bg(theme::hairline())
}

fn wire_button(width: f32, edge: gpui::Hsla) -> gpui::Div {
    div()
        .w(px(width))
        .h(px(30.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(edge)
}

fn wire_window() -> gpui::Div {
    orbist_trace::skip!("Static preview illustration");
    let rows = [
        (tr!("Contract version matches"), tr!("ok"), theme::accent()),
        (tr!("Notes list every change"), tr!("ok"), theme::accent()),
        (
            tr!("Signing material untouched"),
            tr!("ok"),
            theme::accent(),
        ),
        (tr!("Docs page named"), tr!("1 left"), theme::ember()),
    ];
    let header = div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(36.0))
        .px(px(14.0))
        .border_b_1()
        .border_color(theme::hairline())
        .child(
            div()
                .size(px(11.0))
                .rounded(px(3.0))
                .border_1()
                .border_color(theme::accent()),
        )
        .child(wire_bar(70.0, 7.0))
        .child(div().flex_1())
        .child(wire_bar(40.0, 7.0));
    let card = div()
        .w(relative(0.68))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .p(px(24.0))
        .rounded(px(14.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::raised())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .child(
                    div()
                        .size(px(40.0))
                        .rounded_full()
                        .border_1()
                        .border_color(theme::accent())
                        .bg(theme::accent().opacity(0.14)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(wire_bar(260.0, 12.0))
                        .child(wire_bar(140.0, 7.0)),
                ),
        )
        .children(rows.into_iter().map(|(row, value, color)| {
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(theme::surface())
                .child(div().size(px(9.0)).rounded_full().bg(color))
                .child(mono(row, 12.0).flex_1().text_color(theme::muted()))
                .child(mono(value, 11.0).text_color(theme::quiet()))
        }))
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.0))
                .child(wire_button(90.0, theme::hairline_strong()))
                .child(wire_button(110.0, theme::accent()).bg(theme::accent().opacity(0.14))),
        );
    div()
        .w(relative(0.78))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::void())
        .flex()
        .flex_col()
        .child(header)
        .child(div().flex().justify_center().py(px(40.0)).child(card))
}

fn picture(name: &str) -> gpui::Div {
    let body = if std::path::Path::new(name)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
    {
        wire_window()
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

fn viewer_button(
    label: String,
    text: &str,
    glyph: Option<&str>,
    cap: Option<&str>,
) -> gpui::Stateful<gpui::Div> {
    button(SharedString::from(format!("viewer-{text}")), label)
        .h(px(30.0))
        .px(px(10.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .text_size(size_of(12.5))
        .children(glyph.map(|glyph| icon(glyph, 13.0, theme::muted())))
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
    let zoom = tr!("Zoom {a0}%", a0 = shell.zoom);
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
    let zoom_out =
        viewer_button(tr!("Zoom out, -").to_owned(), "−", None, None).on_click(zoom_by(-25));
    let zoom_in =
        viewer_button(tr!("Zoom in, +").to_owned(), "+", None, None).on_click(zoom_by(25));
    let fit = viewer_button(
        labelled(tr!("Fit"), "0"),
        tr!("Fit"),
        Some("max"),
        Some("0"),
    )
    .on_click(zoom_by(0));
    let actual = viewer_button(
        labelled(tr!("Actual size"), "1"),
        tr!("Actual size"),
        Some("actual"),
        Some("1"),
    )
    .on_click(zoom_by(0));
    let zoom_toggle = viewer_button(tr!("Zoom").to_owned(), tr!("Zoom"), Some("zoom"), None)
        .on_click(cx.listener(|shell, _, _, cx| {
            shell.zoom = if shell.zoom > 100 { 100 } else { 200 };
            cx.notify();
        }));
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(52.0))
        .px(px(16.0))
        .border_b_1()
        .border_color(theme::hairline())
        .child(
            control("file-name", Role::Heading, tr!("Picture viewer"))
                .text_size(size_of(14.0))
                .child(name.to_owned()),
        )
        .children(
            shell
                .workspace
                .picture_details(name)
                .map(|details| mono(details, 11.0).text_color(theme::quiet())),
        )
        .child(
            mono(format!("{} / {}", index + 1, total), 11.0)
                .px(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(theme::hairline_strong())
                .text_color(theme::muted()),
        )
        .child(
            control(
                "from-card",
                Role::Label,
                tr!("From card {from}", from = from),
            )
            .text_size(size_of(12.0))
            .text_color(theme::quiet())
            .child(tr!("From card {from}", from = from)),
        )
        .child(div().flex_1())
        .child(control("zoom", Role::Label, zoom).child(mono(format!("{}%", shell.zoom), 12.0)))
        .child(zoom_out)
        .child(zoom_in)
        .child(zoom_toggle)
        .child(fit)
        .child(actual)
        .child(
            viewer_button(
                labelled(tr!("Save"), &keycap_for(&primary_keystroke("s"))),
                tr!("Save"),
                Some("download"),
                Some(&keycap_for(&primary_keystroke("s"))),
            )
            .on_click(cx.listener(|shell, _, _, cx| shell.save_viewed(cx))),
        )
        .child(close(cx))
        .into_any_element()
}

fn strip_item(
    position: usize,
    index: usize,
    file: &str,
    cx: &mut Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    button(("strip", position), tr!("Show {file}", file = file))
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

fn viewer_arrow(
    id: &'static str,
    label: &'static str,
    glyph: &'static str,
    delta: isize,
    cx: &mut Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    orbist_trace::skip!("Renders previous/next navigation arrow in the artifact viewer");
    button(id, label)
        .flex_none()
        .size(px(40.0))
        .rounded_full()
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::raised())
        .child(icon(glyph, 16.0, theme::text()))
        .on_click(cx.listener(move |shell, _, window, cx| shell.move_item(delta, window, cx)))
}

pub fn viewer(shell: &Shell, index: usize, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!(
        "Renders the artifact viewer from card evidence and live artifact metadata"
    );
    let cards = shell.cards();
    let card = shell.deck.current(&cards);
    let artifacts = shell.workspace.artifacts();
    let files = card.map_or_else(Vec::new, |card| card.evidence.clone());
    let files = if files.is_empty() && !artifacts.is_empty() {
        artifacts.iter().map(|item| item.name.clone()).collect()
    } else {
        files
    };
    let from = card.map_or_else(String::new, |card| card.title.clone());
    let name = files.get(index).cloned().unwrap_or_default();
    let missing = shell.missing.contains(&name)
        || artifacts
            .iter()
            .any(|item| item.name == name && item.missing);
    let label = if missing {
        tr!("{name} is missing", name = name)
    } else {
        tr!(
            "Evidence {name}, {a0} of {a1}",
            name = name,
            a0 = index + 1,
            a1 = files.len()
        )
    };
    let top = viewer_top(shell, index, files.len(), &name, &from, cx);
    let previous = viewer_arrow("previous-picture", tr!("Previous picture"), "prev", -1, cx);
    let next = viewer_arrow("next-picture", tr!("Next picture"), "next", 1, cx);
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
                .child(shown),
        )
        .child(next);
    let strip: Vec<_> = files
        .iter()
        .enumerate()
        .map(|(position, file)| strip_item(position, index, file, cx))
        .collect();
    let legend =
        [("← →", "pictures"), ("+ -", "zoom"), (tr!("Esc"), "close")].map(|(cap, what)| {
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
        .bg(theme::void().opacity(0.96))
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

use orbist_protocol::local::{BrowserAction as Action, BrowserFrame};

impl Shell {
    pub(super) fn browser_action(&mut self, action: Action, cx: &mut Context<Self>) {
        orbist_trace::skip!("Page content and input must remain private");
        if let Some(reply) = self.sources().browser(&self.browser_task, action) {
            if let Ok(frame) = reply {
                self.browser_page = Some(frame);
            } else {
                self.browser_page.get_or_insert_default();
                self.set_notice(
                    Some(
                        tr!("Browser unavailable. Check Chromium, site grant and control.").into(),
                    ),
                    cx,
                );
            }
            cx.notify();
        }
    }
}

#[allow(clippy::too_many_lines)]
fn live_browser(shell: &Shell, page: &BrowserFrame, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Render only the selected task's private DOM");
    let Some(worker) = crew(shell)
        .into_iter()
        .find(|worker| worker.key == shell.browser_task)
    else {
        return frame(vec![
            title(tr!("Browser unavailable"), tr!("Browser")),
            close(cx),
        ]);
    };
    let mut parts = record_head(shell, &worker, BROWSER_TAB, tr!("Built-in browser"), cx);
    let mut bar = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .p(px(12.))
        .child(
            div()
                .flex_1()
                .child(gpui_component::input::Input::new(&shell.browser_field)),
        )
        .child(
            chip("grant", tr!("Grant site").into(), false).on_click(cx.listener(
                |shell, _, _, cx| {
                    shell.browser_action(
                        Action::Grant(shell.browser_field.read(cx).value().to_string()),
                        cx,
                    );
                },
            )),
        )
        .child(
            chip("open", tr!("Open URL").into(), false).on_click(cx.listener(
                |shell, _, window, cx| {
                    let url = shell.browser_field.read(cx).value().to_string();
                    shell
                        .browser_field
                        .update(cx, |field, cx| field.set_value("", window, cx));
                    shell.browser_action(Action::Open(url), cx);
                },
            )),
        );
    let held = page.held;
    if !page.address.is_empty() || held {
        bar = bar.child(
            tool(
                if held {
                    tr!("Return control")
                } else {
                    tr!("Take control")
                },
                "pointer",
                if held { theme::violet() } else { theme::text() },
            )
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.browser_action(if held { Action::Return } else { Action::Take }, cx);
            })),
        );
    }
    parts.push(bar.into_any_element());
    let mut body = div()
        .id("browser-dom")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.));
    for site in &page.grants {
        let revoke = site.clone();
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(mono(site.clone(), 12.))
                .child(
                    chip(format!("revoke-{site}"), tr!("Revoke site").into(), false).on_click(
                        cx.listener(move |shell, _, _, cx| {
                            shell.browser_action(Action::Revoke(revoke.clone()), cx);
                        }),
                    ),
                ),
        );
    }
    if !page.address.is_empty() {
        body = body.child(mono(page.address.clone(), 13.).text_color(if held {
            theme::violet()
        } else {
            theme::text()
        }));
        if held {
            let password = page.password;
            if password {
                body = body.child(gpui_component::input::Input::new(&shell.browser_password));
            }
            body = body.child(
                chip(
                    "browser-type",
                    if password {
                        tr!("Enter password")
                    } else {
                        tr!("Type into page")
                    }
                    .into(),
                    true,
                )
                .on_click(cx.listener(move |shell, _, window, cx| {
                    let field = if password {
                        &shell.browser_password
                    } else {
                        &shell.browser_field
                    };
                    let text = field.read(cx).value().to_string();
                    field.update(cx, |field, cx| field.set_value("", window, cx));
                    shell.browser_action(
                        if password {
                            Action::SignIn(text)
                        } else {
                            Action::Input(text)
                        },
                        cx,
                    );
                })),
            );
        }
        body = body.child(div().flex_none().child(page.text.clone()));
        if held {
            for (index, label) in page.controls.iter().enumerate() {
                body = body.child(
                    chip(format!("control-{index}"), label.clone(), false)
                        .flex_none()
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.browser_action(Action::Click(index), cx);
                        })),
                );
            }
        }
    }
    parts.push(body.into_any_element());
    sized_frame(shell.views.frame == Frame::Expanded, parts)
}
