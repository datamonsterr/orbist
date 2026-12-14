use gpui::{
    AnyElement, ClipboardItem, Context, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, relative, svg,
};

use super::Shell;
use super::common::{button, control, icon, mono, size_of};
use super::figures::tone_color;
use crate::card::{Card, Chip, Fact, Figure, Spot, Step, StepState, Tone, mask};
use crate::deck::Answer;
use crate::model::Provider;
use crate::theme;

fn label(id: impl Into<gpui::ElementId>, text: String) -> gpui::Stateful<gpui::Div> {
    control(id, Role::Label, text)
}

fn current_step(steps: &[Step]) -> usize {
    steps
        .iter()
        .position(|step| step.state == StepState::Current)
        .unwrap_or(0)
}

fn shown_step(shell: &Shell, card: &Card, steps: &[Step]) -> usize {
    shell
        .deck
        .step(&card.id)
        .unwrap_or_else(|| current_step(steps))
        .min(steps.len().saturating_sub(1))
}

pub fn on_current_question(shell: &Shell, card: &Card) -> bool {
    match &card.figure {
        Figure::Steps { steps, .. } if card.chip == Chip::Guide => {
            shown_step(shell, card, steps) == current_step(steps)
        }
        _ => true,
    }
}

pub fn question(
    shell: &Shell,
    card: &Card,
    steps: &[Step],
    choices: Vec<AnyElement>,
) -> AnyElement {
    let shown = shown_step(shell, card, steps);
    let answer = match shell.deck.answer(&card.id) {
        Some(Answer::Choice(index)) => card.choices.get(index).cloned(),
        _ => None,
    };
    let mut choices = Some(choices);
    let rows = steps.iter().enumerate().map(|(index, step)| {
        let status = answer
            .clone()
            .filter(|_| index == current_step(steps))
            .unwrap_or_else(|| tr!("Not answered").to_owned());
        let color = if index == shown {
            theme::accent()
        } else {
            theme::hairline()
        };
        let answered = answer.is_some() && index == current_step(steps);
        let state = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(div().size(px(6.0)).rounded_full().bg(if answered {
                theme::accent()
            } else {
                theme::hairline_strong()
            }))
            .child(
                label(("status", index), format!("{}: {status}", step.label))
                    .font_family(theme::mono())
                    .text_size(size_of(11.0))
                    .text_color(theme::muted())
                    .child(status),
            );
        let row = label(("question", index), step.spoken())
            .flex()
            .gap(px(10.0))
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(color)
            .bg(if index == shown {
                theme::accent_wash()
            } else {
                theme::clear()
            })
            .child(mono((index + 1).to_string(), 12.0).text_color(theme::quiet()))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .text_size(size_of(13.0))
                    .when(index != shown, |text| text.text_color(theme::quiet()))
                    .child(step.label.clone())
                    .child(state),
            );
        let under = (index == shown)
            .then(|| choices.take())
            .flatten()
            .unwrap_or_default();
        div().flex().flex_col().gap(px(4.0)).child(row).children(
            under
                .into_iter()
                .map(|choice| div().pl(px(22.0)).child(choice)),
        )
    });
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .children(rows)
        .into_any_element()
}

pub fn stepper(shell: &Shell, card: &Card, steps: &[Step], cx: &mut Context<Shell>) -> AnyElement {
    let shown = shown_step(shell, card, steps);
    let total = steps.len();
    let turn =
        |id: &'static str, name: &'static str, glyph: &str, to: usize, cx: &mut Context<Shell>| {
            let card = card.id.clone();
            button(id, name)
                .size(px(28.0))
                .justify_center()
                .rounded(px(6.0))
                .border_1()
                .border_color(theme::hairline_strong())
                .child(icon(glyph, 14.0, theme::text()))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.deck.set_step(&card, to);
                    cx.notify();
                }))
        };
    let count = tr!("Question {a0} of {total}", a0 = shown + 1, total = total);
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(turn(
            "previous-question",
            tr!("Previous question"),
            "chevron-left",
            shown.saturating_sub(1),
            cx,
        ))
        .child(
            label("question-count", count.clone())
                .text_size(size_of(12.5))
                .text_color(theme::muted())
                .child(count),
        )
        .child(turn(
            "next-question",
            tr!("Next question"),
            "chevron",
            (shown + 1).min(total.saturating_sub(1)),
            cx,
        ))
        .into_any_element()
}

pub fn recommended(card: &Card) -> Option<usize> {
    let primary = card.primary_action()?;
    card.choices
        .iter()
        .position(|choice| primary.label.ends_with(choice.as_str()))
}

pub fn trait_of(card: &Card, index: usize) -> Option<AnyElement> {
    let Figure::Tradeoff { options, .. } = &card.figure else {
        return None;
    };
    let note = options.get(index)?.note.clone();
    Some(
        label(("trait", index), tr!("Trait: {note}", note = note))
            .text_size(size_of(11.5))
            .text_color(theme::quiet())
            .child(note)
            .into_any_element(),
    )
}

pub fn tradeoff_map(card: &Card, x: &str, y: &str, options: &[Spot]) -> AnyElement {
    let best = recommended(card).and_then(|index| card.choices.get(index));
    let spots = options.iter().enumerate().map(|(index, spot)| {
        let lit = best == Some(&spot.label);
        let values = format!("{x} {} · {y} {}", spot.x, spot.y);
        let name = if lit {
            tr!(
                "Recommended: {a0}, {x} {a1}, {y} {a2}",
                a0 = spot.label,
                x = x,
                a1 = spot.x,
                y = y,
                a2 = spot.y
            )
        } else {
            tr!("Option: {a0}", a0 = spot.label)
        };
        let color = if lit { theme::accent() } else { theme::muted() };
        label(("spot", index), name)
            .absolute()
            .left(relative(spot.x * 0.72))
            .top(px((1.0 - spot.y) * 110.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .size(px(if lit { 14.0 } else { 10.0 }))
                            .rounded_full()
                            .bg(color),
                    )
                    .child(
                        div()
                            .text_size(size_of(12.0))
                            .text_color(color)
                            .child(spot.label.clone()),
                    ),
            )
            .children(lit.then(|| mono(values, 11.0).text_color(theme::accent())))
    });
    let axis = |id: &'static str, name: &str, arrow: &str| {
        label(id, tr!("Axis: {name}", name = name))
            .text_size(size_of(11.0))
            .text_color(theme::quiet())
            .child(format!("{name} {arrow}"))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(axis("axis-y", y, "↑"))
        .child(
            div()
                .relative()
                .h(px(150.0))
                .border_l_1()
                .border_b_1()
                .border_color(theme::hairline_strong())
                .children([0.25, 0.5, 0.75].into_iter().flat_map(|at| {
                    [
                        div()
                            .absolute()
                            .left(relative(at))
                            .top_0()
                            .bottom_0()
                            .w(px(1.0))
                            .bg(theme::hairline_faint()),
                        div()
                            .absolute()
                            .top(relative(at))
                            .left_0()
                            .right_0()
                            .h(px(1.0))
                            .bg(theme::hairline_faint()),
                    ]
                }))
                .children(spots),
        )
        .child(div().flex().justify_end().child(axis("axis-x", x, "→")))
        .into_any_element()
}

pub fn allowance_bars(rows: &[Fact]) -> Vec<AnyElement> {
    rows.iter()
        .enumerate()
        .map(|(index, fact)| {
            let (share, note) = fact.value.split_once('%').unwrap_or_default();
            let filled = share.parse::<f32>().unwrap_or(0.0).clamp(0.0, 100.0) / 100.0;
            let color = if fact.tone == Tone::Lava {
                tone_color(fact.tone)
            } else {
                theme::accent()
            };
            let value = format!("{share}% · {}", note.trim_start_matches(", "));
            label(("figure-line", index), fact.spoken())
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .w(px(80.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(size_of(13.0))
                        .children(
                            Provider::ALL
                                .into_iter()
                                .find(|known| known.name() == fact.label)
                                .map(|known| {
                                    svg()
                                        .path(known.mark_path())
                                        .size(px(14.0))
                                        .flex_none()
                                        .text_color(theme::muted())
                                }),
                        )
                        .child(fact.label.clone()),
                )
                .child(
                    control(
                        ("allowance", index),
                        Role::Meter,
                        tr!("Allowance bar: {a0}", a0 = fact.label),
                    )
                    .flex_1()
                    .h(px(8.0))
                    .rounded_full()
                    .bg(theme::track())
                    .child(div().h_full().w(relative(filled)).rounded_full().bg(color)),
                )
                .child(mono(value, 11.5).text_color(color))
                .into_any_element()
        })
        .collect()
}

pub fn command_box(shell: &str, cx: &mut Context<Shell>) -> AnyElement {
    let command = shell.to_owned();
    let shown = mask(shell);
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .p(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::void())
        .child(mono("$".to_owned(), 12.5).text_color(theme::accent()))
        .child(
            label("command", shown.clone())
                .flex_1()
                .min_w_0()
                .font_family(theme::mono())
                .text_size(size_of(12.5))
                .child(shown),
        )
        .child(
            button("copy-command", tr!("Copy command"))
                .px(px(8.0))
                .border_1()
                .border_color(theme::hairline())
                .text_size(size_of(12.0))
                .child(icon("copy", 12.0, theme::muted()))
                .child(tr!("Copy"))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                })),
        )
        .into_any_element()
}

fn row_label(text: &str) -> gpui::Div {
    div()
        .w(px(70.0))
        .flex_none()
        .text_size(size_of(10.5))
        .text_color(theme::quiet())
        .child(text.to_uppercase())
}

fn place(value: &str) -> gpui::Div {
    let value = mask(value);
    let (before, folder) = value
        .split_once("folder ")
        .map_or((value.as_str(), None), |(before, folder)| {
            (before, Some(folder.to_owned()))
        });
    let before = before.replacen(", ", " · ", 1);
    let mut letters = before.chars();
    let words = letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    });
    div()
        .flex()
        .gap(px(4.0))
        .child(match folder {
            Some(_) => format!("{words}folder"),
            None => words,
        })
        .children(folder.map(|folder| mono(folder, 12.5)))
}

pub fn required_lead(card: &Card) -> AnyElement {
    let lead = mask(&card.lead);
    let (head, why) = lead
        .split_once(". ")
        .map_or((lead.clone(), None), |(head, why)| {
            (format!("{head}."), Some(why.to_owned()))
        });
    let why = why.map(|why| {
        label("why-you", tr!("Why you: {why}", why = why))
            .flex()
            .gap(px(8.0))
            .child(row_label(tr!("Why you")))
            .child(div().flex_1().min_w_0().child(why))
    });
    let targets = card.facts.iter().enumerate().map(|(index, fact)| {
        label(("fact", index), fact.spoken())
            .flex()
            .gap(px(8.0))
            .child(row_label(&fact.label))
            .child(place(&fact.value))
    });
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .text_size(size_of(13.0))
        .child(
            label("lead", lead)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon("alert", 14.0, theme::ember()))
                .child(head),
        )
        .children(why)
        .children(targets)
        .into_any_element()
}

fn ringed(glyph: &str, tone: gpui::Hsla) -> gpui::Div {
    div()
        .flex_none()
        .size(px(22.0))
        .rounded_full()
        .border_1()
        .border_color(tone.opacity(0.5))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(glyph, 12.0, tone))
}

pub fn strips(card: &Card, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    card.details
        .iter()
        .enumerate()
        .skip(1)
        .map(|(index, detail)| {
            let yours = detail.label.ends_with("you need to");
            let glyph = if yours {
                "alert"
            } else if detail.label.starts_with("Steps only") {
                "secrets"
            } else {
                "crew"
            };
            let tone = if yours {
                theme::ember()
            } else {
                theme::quiet()
            };
            let rows = detail.lines.iter().enumerate().map(|(position, text)| {
                let id = index * 100 + position;
                let command = text.strip_prefix("Run ").map(str::to_owned);
                let text = mask(text);
                let note = detail.notes.get(position).filter(|note| !note.is_empty());
                let run = command.clone().map(|command| {
                    button(("run", id), tr!("Run in Terminal"))
                        .gap(px(5.0))
                        .px(px(8.0))
                        .border_1()
                        .border_color(theme::hairline())
                        .text_size(size_of(12.0))
                        .child(icon("terminal", 12.0, theme::text()))
                        .child(tr!("Run in Terminal"))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                            shell.set_notice(Some(tr!("Copied {command}", command = command)), cx);
                        }))
                });
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(ringed(
                        if command.is_some() { "terminal" } else { glyph },
                        tone,
                    ))
                    .child(
                        label(("detail-line", id), text.clone())
                            .flex_1()
                            .min_w_0()
                            .text_size(size_of(13.0))
                            .child(text),
                    )
                    .children(note.map(|note| {
                        label(("note", id), note.clone())
                            .font_family(theme::mono())
                            .text_size(size_of(11.0))
                            .text_color(theme::quiet())
                            .child(note.clone())
                    }))
                    .children(run)
            });
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(5.0))
                .p(px(10.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(if yours {
                    theme::ember().opacity(0.5)
                } else {
                    theme::hairline()
                })
                .child(
                    control(("strip", index), Role::Heading, detail.label.clone())
                        .text_size(size_of(10.5))
                        .text_color(tone)
                        .child(detail.label.to_uppercase()),
                )
                .children(rows)
                .into_any_element()
        })
        .collect()
}
