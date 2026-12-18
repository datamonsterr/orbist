use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Styled, div,
    prelude::FluentBuilder, px, svg,
};

use super::super::Shell;
use super::super::common::{heading, icon, mono, size_of};
use super::{Head, act, card, label, outline, row};
use crate::card::mask;
use crate::model::Provider;
use crate::pages::{self, Intent, PageState};
use crate::sources::{Call, Trace, Turn};
use crate::theme;

fn session(index: usize, trace: &Trace, chosen: bool, cx: &mut Context<Shell>) -> AnyElement {
    let path = Provider::ALL
        .into_iter()
        .find(|known| known.name() == trace.provider)
        .map_or("marks/pi.svg", Provider::mark_path);
    act(
        tr!("Session {a0}", a0 = trace.key),
        Intent::Watch(trace.key.clone(), index),
        cx,
    )
    .justify_start()
    .gap(px(10.0))
    .p(px(8.0))
    .rounded(px(10.0))
    .border_1()
    .border_color(if chosen {
        theme::accent()
    } else {
        theme::clear()
    })
    .child(
        svg()
            .path(path)
            .size(px(18.0))
            .flex_none()
            .text_color(if chosen {
                theme::accent()
            } else {
                theme::muted()
            }),
    )
    .child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(mono(trace.key.clone(), 12.5))
            .child(mono(trace.model.clone(), 11.0).text_color(theme::quiet())),
    )
    .child(mono(trace.duration.clone(), 11.0).text_color(theme::quiet()))
    .into_any_element()
}

fn call(call: &Call) -> AnyElement {
    orbist_trace::skip!("Pure render of one Observe tool call row");
    let color = if call.failed {
        theme::lava()
    } else {
        theme::muted()
    };
    let args = mask(&call.args);
    let failed = if call.failed { tr!(", failed") } else { "" };
    let cost = if call.cost.is_empty() {
        mono(String::new(), 11.5)
            .text_color(theme::quiet())
            .into_any_element()
    } else {
        label(call.cost.clone())
            .child(mono(call.cost.clone(), 11.5).text_color(theme::quiet()))
            .into_any_element()
    };
    label(format!("{} {args}{failed}", call.tool))
        .flex()
        .items_center()
        .gap(px(8.0))
        .pl(px(28.0))
        .py(px(3.0))
        .child(icon(if call.failed { "x" } else { "wrench" }, 12.0, color))
        .child(
            div()
                .text_size(size_of(13.0))
                .text_color(color)
                .child(call.tool.clone()),
        )
        .child(
            mono(args, 11.5)
                .flex_1()
                .min_w_0()
                .text_color(theme::quiet()),
        )
        .child(cost)
        .into_any_element()
}

fn turn(number: usize, message: &str, turn: &Turn) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon("clock", 12.0, theme::quiet()))
                .child(
                    div()
                        .flex_1()
                        .text_size(size_of(12.0))
                        .text_color(theme::quiet())
                        .child(tr!("Turn {number}", number = number)),
                )
                .child(
                    div()
                        .w(px(f32::from(turn.share)))
                        .h(px(3.0))
                        .rounded_full()
                        .bg(theme::muted()),
                )
                .child(mono(turn.tokens.clone(), 11.5).text_color(theme::muted())),
        )
        .child(
            label(tr!(
                "Turn {number}: {message}",
                number = number,
                message = message
            ))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(icon("msg", 12.0, theme::muted()))
            .child(div().text_size(size_of(13.5)).child(message.to_owned())),
        )
        .children(turn.calls.iter().map(call))
        .into_any_element()
}

fn detail(trace: &Trace, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Pure render of the selected Observe trace detail pane");
    let watched = &state.observe;
    let watching = watched.session == trace.key;
    let header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(12.0))
        .px(px(16.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme::hairline())
        .child(mono(trace.key.clone(), 15.0))
        .child(mono(trace.model.clone(), 12.0).text_color(theme::quiet()))
        .child(div().flex_1())
        .child(mono(tr!("{a0} in", a0 = trace.input), 12.0))
        .child(mono(tr!("{a0} out", a0 = trace.output), 12.0))
        .when(!trace.duration.is_empty(), |header| {
            header.child(
                label(tr!("Duration: {a0}", a0 = trace.duration))
                    .child(mono(trace.duration.clone(), 12.0).text_color(theme::quiet())),
            )
        });
    let status = watching.then(|| {
        let name = if watched.paused {
            tr!("Resume")
        } else {
            tr!("Pause")
        };
        let text = watched.status();
        row(tr!("Status: {text}", text = text))
            .min_h(px(34.0))
            .py(px(4.0))
            .child(
                div()
                    .flex_1()
                    .text_size(size_of(12.0))
                    .text_color(theme::quiet())
                    .child(text),
            )
            .child(outline(
                tr!("Status: {name}", name = name),
                name,
                Intent::PauseWatching,
                cx,
            ))
    });
    let shown = if watching {
        watched.detail.len()
    } else {
        trace.turns.len()
    };
    let turns: Vec<_> = trace
        .turns
        .iter()
        .take(shown)
        .enumerate()
        .map(|(index, entry)| {
            let message = if watching {
                watched.detail.get(index).cloned().unwrap_or_default()
            } else {
                mask(&entry.message)
            };
            turn(index + 1, &message, entry)
        })
        .collect();
    let done = trace
        .done
        .clone()
        .filter(|_| shown == trace.turns.len())
        .map(|done| {
            label(done.clone())
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon("check", 13.0, theme::accent()))
                .child(div().text_size(size_of(13.5)).child(done))
        });
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(header)
        .children(status)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .p(px(16.0))
                .children(turns)
                .children(done),
        )
        .into_any_element()
}

#[allow(clippy::too_many_lines)]
pub fn view(
    shell: &Shell,
    state: &PageState,
    cx: &mut Context<Shell>,
) -> Option<(Head, Vec<AnyElement>)> {
    orbist_trace::skip!("Pure render of the Observe developer view");
    if !pages::observe_shown(shell.sources()) {
        return None;
    }
    let traces = shell.sources().traces();
    let current = traces
        .iter()
        .find(|trace| trace.key == state.observe.session)
        .or_else(|| traces.first());
    let key = current.map_or_else(String::new, |trace| trace.key.clone());
    let sessions: Vec<_> = traces
        .iter()
        .enumerate()
        .map(|(index, trace)| session(index, trace, trace.key == key, cx))
        .collect();
    let freeze_running = shell.sources().freeze_running();
    let freeze_status = shell.sources().freeze_status();
    let corpus_status = shell.sources().corpus_status();
    let freeze_action = if freeze_running {
        outline(
            tr!("Stop freeze recording"),
            tr!("Stop freeze recording"),
            Intent::StopFreeze,
            cx,
        )
    } else {
        outline(
            tr!("Start freeze recording"),
            tr!("Start freeze recording"),
            Intent::StartFreeze,
            cx,
        )
    };
    let export_action = outline(
        tr!("Export corpus"),
        tr!("Export corpus"),
        Intent::ExportCorpus,
        cx,
    );
    let notice = card().child(
        row(tr!("Only in development and alpha builds"))
            .min_h(px(40.0))
            .child(icon("flask", 15.0, theme::quiet()))
            .child(
                div()
                    .flex_1()
                    .text_size(size_of(13.0))
                    .child(tr!("Only in development and alpha builds")),
            )
            .child(freeze_action)
            .child(export_action),
    );
    let mut elements = vec![notice.into_any_element()];
    if !freeze_status.is_empty() || !corpus_status.is_empty() {
        let mut status = card();
        if !freeze_status.is_empty() {
            status = status.child(
                row(format!("{}: {freeze_status}", tr!("Freeze recorder")))
                    .min_h(px(34.0))
                    .child(
                        div()
                            .flex_1()
                            .text_size(size_of(12.5))
                            .child(tr!("Freeze recorder")),
                    )
                    .child(mono(freeze_status, 12.0).text_color(theme::quiet())),
            );
        }
        if !corpus_status.is_empty() {
            status = status.child(
                row(format!("{}: {corpus_status}", tr!("Export corpus")))
                    .min_h(px(34.0))
                    .child(
                        div()
                            .flex_1()
                            .text_size(size_of(12.5))
                            .child(tr!("Export corpus")),
                    )
                    .child(mono(corpus_status, 12.0).text_color(theme::quiet())),
            );
        }
        elements.push(status.into_any_element());
    }
    let joined = card()
        .id("orbist-developer-tools")
        .flex_row()
        .child(
            div()
                .w(px(230.0))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .p(px(8.0))
                .border_r_1()
                .border_color(theme::hairline())
                .child(div().p(px(6.0)).child(heading(tr!("Sessions"))))
                .children(sessions),
        )
        .when_some(current, |joined, trace| {
            joined.child(detail(trace, state, cx))
        });
    elements.push(joined.into_any_element());
    Some((
        Head::new(tr!("Observe"), tr!("Watch a session turn by turn.")),
        elements,
    ))
}
