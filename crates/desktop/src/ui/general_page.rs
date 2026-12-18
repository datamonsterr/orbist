use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};

use super::Shell;
use super::boards;
use super::common::{icon, mono, size_of};
use crate::pages::Intent;
use crate::sources::{GeneralChoice, GeneralToggle, GeneralView, KEEP_DAYS};
use crate::theme;

fn line(
    name: &'static str,
    label: &str,
    hint: Option<String>,
    first: bool,
    controls: Vec<AnyElement>,
) -> AnyElement {
    orbist_trace::skip!("Renders one General row without mutating state");
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .min_h(px(52.0))
        .px(px(16.0))
        .py(px(8.0))
        .child(icon(name, 16.0, theme::quiet()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(size_of(14.0))
                        .text_color(theme::text())
                        .child(label.to_owned()),
                )
                .children(hint.map(|hint| {
                    div()
                        .text_size(size_of(12.5))
                        .text_color(theme::quiet())
                        .child(hint)
                })),
        );
    if !first {
        row = row.border_t_1().border_color(theme::hairline_faint());
    }
    row.children(controls).into_any_element()
}

fn card(name: &str, rows: Vec<AnyElement>) -> AnyElement {
    orbist_trace::skip!("Wraps General rows in a titled card");
    boards::section(name, boards::card().children(rows))
}

fn toggle(
    row: (&'static str, &str, bool),
    state: &GeneralToggle,
    choice: fn(bool) -> GeneralChoice,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Draws a switch or the reason the control is unavailable");
    let (name, label, first) = row;
    let control = match &state.unsupported {
        Some(reason) => boards::label(format!("{label}: {reason}"))
            .child(mono(reason.clone(), 12.0).text_color(theme::muted()))
            .into_any_element(),
        None => boards::switch(label, state.on, Intent::General(choice(!state.on)), cx),
    };
    line(name, label, None, first, vec![control])
}

fn days_label(days: u32) -> String {
    orbist_trace::skip!("Pure label for a retention period");
    match days {
        0 => tr!("Forever").to_owned(),
        1 => tr!("1 day").to_owned(),
        7 => tr!("7 days").to_owned(),
        _ => tr!("30 days").to_owned(),
    }
}

fn working_files(view: &GeneralView, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Draws working-file retention controls");
    let keep = tr!("Keep a closed task's working files");
    let how = tr!("How long to keep working files");
    let options = KEEP_DAYS
        .iter()
        .map(|days| {
            (
                days_label(*days),
                Intent::General(GeneralChoice::KeepDays(*days)),
            )
        })
        .collect();
    let picked = KEEP_DAYS
        .iter()
        .position(|days| *days == view.keep_days)
        .unwrap_or(0);
    card(
        tr!("Working files"),
        vec![
            line(
                "projects",
                keep,
                Some(tr!("Off removes eligible copies at the next sweep after closure").to_owned()),
                true,
                vec![boards::switch(
                    keep,
                    view.keep_files,
                    Intent::General(GeneralChoice::KeepFiles(!view.keep_files)),
                    cx,
                )],
            ),
            line(
                "clock",
                how,
                Some(
                    tr!("Only clean copies whose changes are saved elsewhere are removed")
                        .to_owned(),
                ),
                false,
                vec![
                    boards::label(format!("{how}, {}", days_label(view.keep_days)))
                        .child(mono(days_label(view.keep_days), 12.0))
                        .into_any_element(),
                    boards::segmented(how, options, picked, cx),
                ],
            ),
        ],
    )
}

fn policy(shell: &Shell) -> AnyElement {
    orbist_trace::skip!("Draws read-only Claude Code policy from the live permission view");
    let managed = shell.sources().permissions().managed.map_or_else(
        || tr!("None").to_owned(),
        |(source, count)| format!("{source} · {count}"),
    );
    let value = |text: String| {
        vec![
            boards::label(text.clone())
                .child(mono(text, 12.0).text_color(theme::muted()))
                .into_any_element(),
        ]
    };
    card(
        tr!("Claude Code policy"),
        vec![
            line(
                "claude",
                tr!("Claude crewmates"),
                Some(
                    tr!("Claude Code runs without its own prompts. Orbist asks before publish, deploy, secrets and spend.")
                        .to_owned(),
                ),
                true,
                value(tr!("Orbist approves").to_owned()),
            ),
            line(
                "building",
                tr!("Set by your organization"),
                None,
                false,
                value(managed),
            ),
        ],
    )
}

pub fn sections(shell: &Shell, view: &GeneralView, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    orbist_trace::skip!("Composes the live General sections from saved choices");
    vec![
        card(
            tr!("Everyday"),
            vec![
                toggle(
                    ("power", tr!("Start at login"), true),
                    &view.start_at_login,
                    GeneralChoice::StartAtLogin,
                    cx,
                ),
                toggle(
                    ("bell", tr!("Notify me when my first mate needs me"), false),
                    &view.notify,
                    GeneralChoice::Notify,
                    cx,
                ),
                toggle(
                    ("monitor", tr!("Show in dock"), false),
                    &view.show_in_dock,
                    GeneralChoice::ShowInDock,
                    cx,
                ),
            ],
        ),
        working_files(view, cx),
        policy(shell),
    ]
}
