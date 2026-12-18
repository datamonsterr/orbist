use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Role,
    SharedString, Size, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
    relative,
};
use gpui_component::input::Input;

use super::Shell;
use super::card_figures;
use super::card_parts::{
    self, allowance_bars, command_box, question, required_lead, strips, tradeoff_map,
};
use super::common::{button, control, icon, keycap, mono, size_of};
use super::figures::{self, tone_color};
use super::search_panel::scrim;
use super::stage::state_color;
use crate::card::{Action, Card, Chip, Fact, Figure, Hotkey, StepState, glyph, mask};
use crate::deck::{Answer, CardSize, CardView};
use crate::keys::{Command, keycap_for, labelled, primary_keystroke};
use crate::model::{CrewState, Provider, Speaker};
use crate::theme;

pub fn hotkey_cap(hotkey: Hotkey) -> Option<String> {
    let keystroke = match hotkey {
        Hotkey::None => return None,
        Hotkey::Enter => "enter".to_owned(),
        Hotkey::Escape => "escape".to_owned(),
        Hotkey::Primary(key) => primary_keystroke(key),
        Hotkey::PrimaryEnter => primary_keystroke("enter"),
    };
    Some(keycap_for(&keystroke))
}

pub fn takes_reply(card: &Card) -> bool {
    !matches!(card.chip, Chip::Note | Chip::Merge)
}

fn chip_color(chip: Chip) -> gpui::Hsla {
    match chip {
        Chip::Attention => theme::lava(),
        Chip::Note | Chip::Ended | Chip::Past => theme::muted(),
        _ => theme::accent(),
    }
}

fn kind_icon(chip: Chip) -> &'static str {
    match chip {
        Chip::Attention => "alert",
        Chip::RequiredAction => "terminal",
        Chip::Note => "doc",
        Chip::Merge => "branch",
        Chip::Secrets => "secrets",
        Chip::Setup => "sliders",
        Chip::Guide => "runbooks",
        Chip::Ended | Chip::Past => "clock",
        Chip::Decision | Chip::QuickAnswer => "hexagon",
    }
}

fn agent(card: &Card) -> Option<Provider> {
    card.byline.split(" · ").find_map(|part| {
        Provider::ALL
            .into_iter()
            .find(|provider| provider.name().eq_ignore_ascii_case(part))
    })
}

fn line(id: impl Into<gpui::ElementId>, text: String) -> gpui::Stateful<gpui::Div> {
    control(id, Role::Label, text.clone())
        .text_size(size_of(13.0))
        .child(text)
}

fn pod(card: &Card) -> AnyElement {
    let color = chip_color(card.chip);
    let mark = agent(card).map_or_else(
        || icon(kind_icon(card.chip), 18.0, color),
        |provider| {
            gpui::svg()
                .path(provider.mark_path())
                .size(px(20.0))
                .text_color(color)
                .into_any_element()
        },
    );
    div()
        .flex_none()
        .size(px(36.0))
        .rounded_full()
        .border_1()
        .when(
            matches!(card.figure, Figure::Log { .. } | Figure::Timeline { .. }),
            Styled::border_dashed,
        )
        .border_color(color.opacity(0.6))
        .bg(color.opacity(0.1))
        .flex()
        .items_center()
        .justify_center()
        .child(mark)
        .into_any_element()
}

fn verdict_pill(verdict: &str) -> gpui::Div {
    let color = theme::accent();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(5.0))
        .px(px(9.0))
        .py(px(3.0))
        .rounded_full()
        .bg(color.opacity(0.14))
        .text_size(size_of(11.5))
        .text_color(color)
        .child(icon("check", 12.0, color))
        .child(crate::locale::shown(verdict))
}

fn pill(chip: Chip) -> gpui::Div {
    let color = chip_color(chip);
    let shown = if chip == Chip::Merge {
        Chip::Decision
    } else {
        chip
    };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(5.0))
        .px(px(9.0))
        .py(px(3.0))
        .rounded_full()
        .bg(color.opacity(0.14))
        .text_size(size_of(11.5))
        .text_color(color)
        .children((chip == Chip::Attention).then(|| icon("alert", 12.0, color)))
        .child(shown.label())
}

fn head(card: &Card) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(pod(card))
        .child(
            control(
                "card-head",
                Role::Heading,
                format!("{}, {}", card.chip.label(), card.title),
            )
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(div().text_size(size_of(16.0)).child(card.title.clone()))
            .child(mono(card.byline.clone(), 11.5).text_color(theme::quiet())),
        )
        .children((card.chip == Chip::Merge).then(|| figures::radar(card)))
        .child(if card.verdict.is_empty() {
            pill(card.chip)
        } else {
            verdict_pill(&card.verdict)
        })
}

fn bar(text: String, color: gpui::Hsla, index: usize) -> gpui::Stateful<gpui::Div> {
    line(("figure-line", index), text)
        .flex()
        .items_center()
        .gap(px(8.0))
        .border_l_2()
        .border_color(color)
        .pl(px(8.0))
}

fn figure_body(shell: &Shell, figure: &Figure, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let color = |highlight: bool| {
        if highlight {
            theme::accent()
        } else {
            theme::hairline_strong()
        }
    };
    match figure {
        Figure::None
        | Figure::Tradeoff { .. }
        | Figure::SignIn { .. }
        | Figure::Log { .. }
        | Figure::Timeline { .. } => Vec::new(),
        Figure::Rows { rows, .. } if rows.iter().all(|row| row.value.starts_with('+')) => {
            figures::diff_map(rows)
        }
        Figure::Rows { rows, .. } if rows.iter().all(|row| row.value.contains('%')) => {
            allowance_bars(rows)
        }
        Figure::Rows { rows, .. } | Figure::Swimlane { lanes: rows, .. } => rows
            .iter()
            .enumerate()
            .map(|(index, fact)| {
                bar(fact.spoken(), tone_color(fact.tone).opacity(0.7), index).into_any_element()
            })
            .collect(),
        Figure::Steps { steps, .. } => steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let edge = match step.state {
                    StepState::Current => theme::accent(),
                    StepState::Failed => theme::lava(),
                    StepState::Done => theme::muted(),
                    StepState::Waiting => theme::hairline_strong(),
                };
                bar(step.spoken(), edge, index).into_any_element()
            })
            .collect(),
        Figure::BeforeAfter { before, after } => vec![
            div()
                .flex()
                .gap(px(8.0))
                .child(bar(tr!("Before: {before}", before = before), color(false), 0).flex_1())
                .child(bar(tr!("After: {after}", after = after), color(true), 1).flex_1())
                .into_any_element(),
        ],
        Figure::Prototype { controls, .. } => figures::preview(shell, controls, cx),
        Figure::Motion { millis, .. } => vec![
            div()
                .h(px(3.0))
                .w(relative(
                    f32::from(u16::try_from(*millis).unwrap_or(u16::MAX)) / 720.0,
                ))
                .bg(theme::accent())
                .into_any_element(),
        ],
        Figure::Command { shell, .. } => vec![command_box(shell, cx)],
    }
}

fn figure(shell: &Shell, card: &Card, cx: &mut Context<Shell>) -> Option<AnyElement> {
    if card.figure == Figure::None {
        return None;
    }
    let caption = card.figure.spoken().into_iter().next().unwrap_or_default();
    if card.figure.holds_the_lead() {
        return Some(drawn(card));
    }
    let guide = card.chip == Chip::Guide && matches!(card.figure, Figure::Steps { .. });
    let changes = matches!(&card.figure, Figure::Rows { rows, .. } if rows.iter().all(|row| row.value.starts_with('+')));
    let bare = guide || changes || matches!(card.figure, Figure::Prototype { .. });
    let captioned = !bare
        && !matches!(
            card.figure,
            Figure::Command { .. } | Figure::BeforeAfter { .. } | Figure::Tradeoff { .. }
        );
    let body = match &card.figure {
        Figure::Steps { steps, .. } if card.chip == Chip::Guide => {
            vec![question(shell, card, steps, choices(shell, card, cx))]
        }
        Figure::Tradeoff { x, y, options } => vec![tradeoff_map(card, x, y, options)],
        Figure::Rows { rows, .. } if changes => files(shell, card, rows, cx),
        other => figure_body(shell, other, cx),
    };
    Some(
        control(
            "figure",
            Role::Figure,
            tr!("Figure: {a0}", a0 = card.figure.kind()),
        )
        .flex()
        .flex_col()
        .gap(px(6.0))
        .when(!bare, |figure| {
            figure
                .p(px(10.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme::hairline())
        })
        .children(captioned.then(|| line("caption", caption).text_color(theme::quiet())))
        .children(body)
        .into_any_element(),
    )
}

const PATCH: usize = 100;

fn files(shell: &Shell, card: &Card, rows: &[Fact], cx: &mut Context<Shell>) -> Vec<AnyElement> {
    figures::diff_map(rows)
        .into_iter()
        .zip(rows)
        .enumerate()
        .map(|(index, (row, fact))| {
            let Some(patch) = card.patches.iter().find(|patch| patch.label == fact.label) else {
                return div().pl(px(22.0)).child(row).into_any_element();
            };
            let open = shell.deck.detail_open(&card.id, PATCH + index);
            let verb = if open { tr!("hide") } else { tr!("show") };
            let chevron = if open { "chevron-down" } else { "chevron" };
            let toggle = button(
                ("patch", index),
                tr!("{a0}, {verb} details", a0 = fact.label, verb = verb),
            )
            .p(px(0.0))
            .gap(px(8.0))
            .child(icon(chevron, 14.0, theme::quiet()))
            .child(div().flex_1().child(row))
            .on_click(cx.listener(move |shell, _, _, cx| shell.toggle_detail(PATCH + index, cx)));
            div()
                .flex()
                .flex_col()
                .child(toggle)
                .children(open.then(|| patch_lines(&patch.lines)))
                .into_any_element()
        })
        .collect()
}

fn patch_lines(lines: &[String]) -> gpui::Div {
    div()
        .ml(px(22.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(theme::hairline())
        .py(px(3.0))
        .children(lines.iter().map(|text| {
            let added = text.starts_with('+');
            mono(mask(text), 11.0)
                .px(px(8.0))
                .when(added, |row| row.bg(theme::accent().opacity(0.08)))
                .text_color(if added {
                    theme::accent()
                } else {
                    theme::quiet()
                })
        }))
}

fn said(card: &Card) -> gpui::Stateful<gpui::Div> {
    line("lead", mask(&card.lead))
        .font_family(theme::reading())
        .text_color(theme::muted())
}

fn drawn(card: &Card) -> AnyElement {
    let body = match &card.figure {
        Figure::SignIn { wait } => card_figures::sign_in(agent(card), said(card), wait),
        Figure::Log { lines } => card_figures::log(lines, said(card)),
        Figure::Timeline { stuck } => card_figures::timeline(&card.lead, stuck),
        _ => div(),
    };
    control(
        "figure",
        Role::Figure,
        tr!("Figure: {a0}", a0 = card.figure.kind()),
    )
    .child(body)
    .into_any_element()
}

fn column(title: &str) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .text_size(size_of(10.5))
                .text_color(theme::quiet())
                .child(title.to_uppercase()),
        )
}

fn merge_columns(shell: &Shell, card: &Card, cx: &mut Context<Shell>) -> gpui::Div {
    let why = card
        .lead
        .split(". ")
        .map(|sentence| sentence.trim_end_matches('.').to_owned())
        .enumerate()
        .map(|(index, sentence)| {
            div()
                .flex()
                .gap(px(6.0))
                .child(icon(
                    if index == 1 { "shield" } else { "check" },
                    12.0,
                    theme::accent(),
                ))
                .child(
                    line(("why", index), mask(&sentence))
                        .flex_1()
                        .min_w_0()
                        .text_color(theme::muted()),
                )
        });
    div()
        .flex()
        .gap(px(14.0))
        .child(column(tr!("Why")).w(px(190.0)).flex_none().children(why))
        .child(
            column(tr!("What changed")).child(
                control(
                    "figure",
                    Role::Figure,
                    tr!("Figure: {a0}", a0 = card.figure.kind()),
                )
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(figure_body(shell, &card.figure, cx)),
            ),
        )
        .child(
            column(tr!("Before / After"))
                .w(px(170.0))
                .flex_none()
                .child(figures::before_after()),
        )
}

fn choices(shell: &Shell, card: &Card, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    if !card_parts::on_current_question(shell, card) {
        return Vec::new();
    }
    let chosen = shell.deck.answer(&card.id);
    let recommended = card_parts::recommended(card);
    card.choices
        .iter()
        .enumerate()
        .map(|(index, choice)| {
            let cap = keycap_for(&primary_keystroke(&(index + 1).to_string()));
            let picked = chosen == Some(Answer::Choice(index));
            let lit = picked || (chosen.is_none() && recommended == Some(index));
            button(("choice", index), labelled(choice, &cap))
                .aria_selected(picked)
                .justify_start()
                .gap(px(10.0))
                .h(px(30.0))
                .px(px(10.0))
                .border_1()
                .border_color(if lit {
                    theme::accent()
                } else {
                    theme::hairline()
                })
                .bg(if lit {
                    theme::accent_wash()
                } else {
                    theme::clear()
                })
                .text_size(size_of(13.0))
                .child(keycap(cap))
                .child(div().flex_1().child(choice.clone()))
                .children(card_parts::trait_of(card, index))
                .on_click(cx.listener(move |shell, _, _, cx| shell.choose(index, cx)))
                .into_any_element()
        })
        .collect()
}

fn detail_lines(index: usize, lines: &[String]) -> impl Iterator<Item = AnyElement> {
    lines.iter().enumerate().map(move |(position, text)| {
        line(("detail-line", index * 100 + position), mask(text))
            .pl(px(16.0))
            .into_any_element()
    })
}

fn details(shell: &Shell, card: &Card, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let shown = if card.chip == Chip::Merge {
        1
    } else {
        card.details.len()
    };
    card.details
        .iter()
        .take(shown)
        .enumerate()
        .map(|(index, detail)| {
            let open = shell.deck.detail_open(&card.id, index);
            let verb = if open { tr!("hide") } else { tr!("show") };
            let toggle = button(
                ("detail", index),
                tr!("{a0}, {verb} details", a0 = detail.label, verb = verb),
            )
            .justify_start()
            .text_size(size_of(12.5))
            .text_color(theme::muted())
            .child(if open { "▾" } else { "▸" })
            .child(detail.label.clone())
            .on_click(cx.listener(move |shell, _, _, cx| shell.toggle_detail(index, cx)));
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(toggle)
                .children(
                    open.then(|| detail_lines(index, &detail.lines))
                        .into_iter()
                        .flatten(),
                )
                .into_any_element()
        })
        .collect()
}

fn action_button(
    shell: &Shell,
    card: &Card,
    index: usize,
    action: &Action,
    inert: bool,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Renders card decisions without submitting an answer");
    let name = if action.primary && matches!(card.figure, Figure::Prototype { .. }) {
        tr!("Keep {a0}", a0 = figures::speed_name(shell.views.speed))
    } else {
        card.action_label(action).to_owned()
    };
    let cap = hotkey_cap(action.hotkey);
    let label = cap
        .as_ref()
        .map_or_else(|| name.clone(), |cap| labelled(&name, cap));
    button(("card-action", index), label)
        .h(px(32.0))
        .px(px(12.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(if action.primary {
            theme::accent()
        } else {
            theme::hairline()
        })
        .bg(if action.primary && !inert {
            theme::accent_wash()
        } else {
            theme::clear()
        })
        .text_color(if inert { theme::quiet() } else { theme::text() })
        .text_size(size_of(13.0))
        .children(glyph(&name).map(|glyph| icon(glyph, 14.0, theme::text())))
        .child(name)
        .children(cap.map(keycap))
        .on_click(cx.listener(move |shell, _, window, cx| shell.act(index, window, cx)))
        .into_any_element()
}

fn footer(shell: &Shell, card: &Card, inert: bool, cx: &mut Context<Shell>) -> gpui::Div {
    let mut actions = card
        .actions
        .iter()
        .enumerate()
        .rev()
        .map(|(index, action)| action_button(shell, card, index, action, inert, cx))
        .collect::<Vec<_>>();
    let row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .pt(px(10.0))
        .border_t_1()
        .border_color(theme::hairline());
    let left = match (&card.figure, card.chip) {
        (_, Chip::Merge) if actions.len() > 2 => Some(actions.remove(0)),
        (Figure::Command { done_when, .. }, _) => Some(
            line("done-when", done_when.clone())
                .max_w(px(260.0))
                .text_color(theme::quiet())
                .into_any_element(),
        ),
        (_, Chip::Note) => Some(
            line("no-answer", tr!("No answer needed").to_owned())
                .text_color(theme::quiet())
                .into_any_element(),
        ),
        (Figure::Steps { steps, .. }, Chip::Guide) => {
            Some(card_parts::stepper(shell, card, steps, cx))
        }
        _ => None,
    };
    let spread = card.chip == Chip::Attention
        || matches!(
            card.figure,
            Figure::Prototype { .. } | Figure::Tradeoff { .. }
        );
    let leading = if spread {
        let fix = actions.split_off(actions.len().saturating_sub(1));
        std::mem::replace(&mut actions, fix)
    } else {
        Vec::new()
    };
    row.children(left)
        .children(leading)
        .child(div().flex_1())
        .children(actions)
}

fn tool(
    id: &'static str,
    name: &str,
    short: &str,
    glyph: &str,
    cap: String,
    cx: &mut Context<Shell>,
    run: fn(&mut Shell, &mut gpui::Window, &mut Context<Shell>),
) -> AnyElement {
    button(id, labelled(name, &cap))
        .h(px(26.0))
        .px(px(6.0))
        .gap(px(4.0))
        .text_size(size_of(11.5))
        .text_color(theme::muted())
        .border_1()
        .border_color(theme::hairline())
        .rounded_full()
        .child(icon(glyph, 13.0, theme::muted()))
        .child(short.to_owned())
        .child(keycap(cap))
        .on_click(cx.listener(move |shell, _, window, cx| run(shell, window, cx)))
        .into_any_element()
}

fn tools(shell: &Shell, cx: &mut Context<Shell>) -> gpui::Div {
    let cap = |command| shell.keymap.keycap(command);
    let size = if shell.deck.maximized() {
        tr!("Smaller")
    } else {
        tr!("Maximize")
    };
    div()
        .flex()
        .flex_wrap()
        .justify_between()
        .gap(px(6.0))
        .child(tool(
            "find-in-card",
            tr!("Find in this card"),
            tr!("Find"),
            "search",
            cap(Command::FindInCard),
            cx,
            |shell, _, cx| shell.set_notice(Some(tr!("Find in this card").to_owned()), cx),
        ))
        .child(tool(
            "point-at",
            tr!("Point at a part"),
            tr!("Point at"),
            "pin",
            cap(Command::PointAt),
            cx,
            |shell, _, cx| shell.set_notice(Some(tr!("Point at a part").to_owned()), cx),
        ))
        .child(tool(
            "maximize",
            size,
            size,
            "monitor",
            cap(Command::Maximize),
            cx,
            |shell, _, cx| {
                shell.deck.toggle_maximized();
                cx.notify();
            },
        ))
        .child(tool(
            "put-aside",
            tr!("Put aside"),
            tr!("Put aside"),
            "clock",
            cap(Command::PutAside),
            cx,
            Shell::put_aside,
        ))
}

fn sizes(shell: &Shell, cx: &mut Context<Shell>) -> gpui::Div {
    let steps = CardSize::ALL.map(|step| {
        let current = shell.deck.size() == step;
        segment(
            step.name(),
            tr!("{a0} size", a0 = step.name()),
            step.name(),
            current,
        )
        .on_click(cx.listener(move |shell, _, _, cx| {
            shell.deck.set_size(step);
            cx.notify();
        }))
    });
    div().flex().gap(px(2.0)).children(steps)
}

fn segment(
    id: &'static str,
    label: String,
    text: &str,
    current: bool,
) -> gpui::Stateful<gpui::Div> {
    button(id, label)
        .role(Role::Tab)
        .aria_selected(current)
        .h(px(26.0))
        .px(px(10.0))
        .border_1()
        .border_color(if current {
            theme::accent()
        } else {
            theme::clear()
        })
        .bg(if current {
            theme::hover()
        } else {
            theme::clear()
        })
        .text_size(size_of(12.0))
        .child(text.to_owned())
}

fn switcher(shell: &Shell, cx: &mut Context<Shell>) -> gpui::Div {
    let views = CardView::ALL.into_iter().enumerate().map(|(index, view)| {
        let current = shell.deck.view == view;
        segment(
            view.name(),
            tr!("{a0} view", a0 = view.name()),
            view.name(),
            current,
        )
        .child(keycap(keycap_for(&format!("alt-{}", index + 1))))
        .on_click(cx.listener(move |shell, _, window, cx| {
            shell.show_cards_as(view, window, cx);
        }))
    });
    div()
        .flex()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::hairline())
        .children(views)
}

fn body(
    shell: &Shell,
    card: &Card,
    height: f32,
    cx: &mut Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    orbist_trace::skip!("Renders card decisions without submitting an answer");
    let chosen = shell.deck.answer(&card.id);
    let inert = shell.deck.inert(card);
    let merge = card.chip == Chip::Merge;
    let banded = matches!(card.chip, Chip::Merge | Chip::Note) && card.facts.len() > 2;
    let outcome = match chosen {
        Some(Answer::Choice(index)) => card
            .choices
            .get(index)
            .map(|choice| tr!("Chosen: {choice}", choice = choice)),
        Some(Answer::Action(index)) => card
            .actions
            .get(index)
            .map(|action| tr!("Chosen: {a0}", a0 = card.action_label(action))),
        Some(Answer::Free) => Some(tr!("Answered: {a0}", a0 = shell.deck.draft(&card.id))),
        None => None,
    };
    let facts = card.facts.iter().enumerate().map(|(index, fact)| {
        control(("fact", index), Role::Label, fact.spoken())
            .flex()
            .gap(px(5.0))
            .text_size(size_of(12.5))
            .child(div().text_color(theme::quiet()).child(mask(&fact.label)))
            .children(
                (!fact.value.is_empty())
                    .then(|| mono(mask(&fact.value), 12.0).text_color(tone_color(fact.tone))),
            )
    });
    let required = card.chip == Chip::RequiredAction && !card.facts.is_empty();
    let spoken_by_figure = card.figure.holds_the_lead();
    let bars_first = matches!(&card.figure, Figure::Rows { rows, .. } if rows.iter().all(|row| row.value.contains('%')));
    let stepped = card.chip == Chip::Guide && matches!(card.figure, Figure::Steps { .. });
    let lead = (!card.lead.is_empty() && !merge && !required && !spoken_by_figure && !stepped)
        .then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .children(matches!(card.figure, Figure::Prototype { .. }).then(|| {
                    control("revised", Role::Label, tr!("Revised"))
                        .px(px(6.0))
                        .rounded(px(4.0))
                        .bg(theme::ember().opacity(0.14))
                        .text_color(theme::ember())
                        .child(mono(tr!("Revised"), 11.0))
                }))
                .child(said(card))
        });
    let middle = if merge {
        vec![merge_columns(shell, card, cx).into_any_element()]
    } else {
        figure(shell, card, cx).into_iter().collect()
    };
    let (early, late) = if bars_first {
        (None, lead)
    } else {
        (lead, None)
    };
    let choices = if stepped {
        Vec::new()
    } else {
        choices(shell, card, cx)
    };
    let details = details(shell, card, cx);
    let answering = !inert && takes_reply(card);
    let footer = footer(shell, card, inert, cx);
    div()
        .id("card-body")
        .flex()
        .flex_col()
        .gap(px(if merge { 7.0 } else { 10.0 }))
        .max_h(px(height))
        .overflow_y_scroll()
        .child(head(card))
        .children(early)
        .children(required.then(|| required_lead(card)))
        .children(banded.then(|| figures::stats(card)))
        .children(
            (!banded && !required).then(|| div().flex().flex_wrap().gap(px(12.0)).children(facts)),
        )
        .children(middle)
        .children(late)
        .children(choices)
        .children(answering.then(|| reply(shell)))
        .children(details)
        .children(claims(card))
        .children(outcome.map(|text| line("outcome", text).text_color(theme::accent())))
        .children(inert.then(|| {
            line("inert", tr!("Nothing more to do on this card").to_owned())
                .text_color(theme::quiet())
        }))
        .child(footer)
        .children(merge.then(|| strips(card, cx)).into_iter().flatten())
}

fn claims(card: &Card) -> Option<gpui::Div> {
    let beside = card.chip == Chip::Note;
    let marks = ["scope", "shield", "flask"];
    let rows = card.claims.iter().enumerate().map(|(index, claim)| {
        control(("claim", index), Role::Label, claim.clone())
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(size_of(12.5))
            .when(beside, |row| row.flex_1().min_w_0())
            .child(icon(
                if beside {
                    marks[index % marks.len()]
                } else {
                    "check"
                },
                14.0,
                theme::accent(),
            ))
            .child(div().min_w_0().child(claim.clone()))
    });
    (!card.claims.is_empty()).then(|| {
        div()
            .flex()
            .when(!beside, gpui::Styled::flex_col)
            .gap(px(if beside { 12.0 } else { 4.0 }))
            .children(rows)
    })
}

fn reply(shell: &Shell) -> gpui::Stateful<gpui::Div> {
    control("free-answer", Role::Group, tr!("Your own answer"))
        .flex_none()
        .h(px(34.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme::hairline())
        .child(icon("send", 14.0, theme::quiet()))
        .child(
            div()
                .flex_1()
                .child(Input::new(&shell.reply).appearance(false)),
        )
        .child(keycap(keycap_for("enter")))
}

fn sheet(width: f32) -> gpui::Div {
    div()
        .w(px(width))
        .rounded(px(16.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::raised())
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
}

fn close(cx: &mut Context<Shell>) -> AnyElement {
    button("close-card", Command::Dismiss.accessible_label())
        .p(px(4.0))
        .child(keycap(Command::Dismiss.keycap()))
        .on_click(cx.listener(|shell, _, window, cx| shell.dismiss(window, cx)))
        .into_any_element()
}

fn pager(shell: &Shell, cards: &[Card], cx: &mut Context<Shell>) -> gpui::Div {
    let position = shell.deck.position(cards);
    let total = shell.deck.visible(cards).len();
    let unseen = shell.deck.unseen(cards);
    let turn =
        |id: &'static str, name: &str, glyph: &str, delta: isize, cx: &mut Context<Shell>| {
            button(id, labelled(name, glyph))
                .p(px(4.0))
                .child(keycap(glyph.to_owned()))
                .on_click(
                    cx.listener(move |shell, _, window, cx| shell.turn_card(delta, window, cx)),
                )
        };
    let count = tr!("Card {a0} of {total}", a0 = position + 1, total = total);
    let many = total > 1;
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .children(many.then(|| turn("previous-card", tr!("Previous card"), "←", -1, cx)))
        .children(many.then(|| {
            control("count", Role::Label, count)
                .font_family(theme::mono())
                .child(format!("{} / {total}", position + 1))
        }))
        .children(many.then(|| turn("next-card", tr!("Next card"), "→", 1, cx)))
        .children((unseen > 0).then(|| {
            line("unseen", tr!("{unseen} new", unseen = unseen))
                .px(px(8.0))
                .rounded_full()
                .border_1()
                .border_color(theme::accent())
                .text_color(theme::accent())
        }))
        .child(sizes(shell, cx))
}

fn aside_row(shell: &Shell, cards: &[Card], cx: &mut Context<Shell>) -> Option<AnyElement> {
    let count = shell.deck.aside_count(cards);
    (count > 0).then(|| {
        button("put-aside-fold", tr!("Put aside: {count}", count = count))
            .justify_start()
            .h(px(28.0))
            .border_t_1()
            .border_color(theme::hairline())
            .text_size(size_of(12.5))
            .text_color(theme::muted())
            .child(icon("chevron", 12.0, theme::quiet()))
            .child(tr!("Put aside · {count}", count = count))
            .on_click(cx.listener(|shell, _, _, cx| {
                shell.deck.restore_all();
                cx.notify();
            }))
            .into_any_element()
    })
}

fn list(shell: &Shell, cards: &[Card], cx: &mut Context<Shell>) -> gpui::Stateful<gpui::Div> {
    let position = shell.deck.position(cards);
    let rows = shell
        .deck
        .visible(cards)
        .into_iter()
        .enumerate()
        .map(|(index, card)| {
            let color = chip_color(card.chip);
            let mut parts = card.byline.split(" · ");
            let tag = parts.next().unwrap_or_default().to_owned();
            let age = parts.nth(1).map(str::to_owned);
            button(("list-row", index), tr!("List row: {a0}", a0 = card.title))
                .role(Role::ListBoxOption)
                .aria_selected(index == position)
                .justify_start()
                .gap(px(10.0))
                .h(px(40.0))
                .px(px(6.0))
                .bg(if index == position {
                    theme::hover()
                } else {
                    theme::clear()
                })
                .child(
                    div()
                        .flex_none()
                        .size(px(26.0))
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(color.opacity(0.7))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(kind_icon(card.chip), 13.0, color)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(size_of(13.0))
                        .child(card.title.clone()),
                )
                .child(mono(tag, 11.0).text_color(theme::quiet()))
                .children(age.map(|age| {
                    control(("age", index), Role::Label, tr!("Age: {age}", age = age))
                        .w(px(48.0))
                        .flex()
                        .justify_end()
                        .child(mono(age, 11.0).text_color(theme::muted()))
                }))
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.select_card(index, window, cx);
                }))
        })
        .collect::<Vec<_>>();
    div()
        .id("card-list")
        .max_h(px(420.0))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .children(rows)
}

fn replied(shell: &Shell, card: &Card) -> String {
    orbist_trace::skip!("Renders card decisions without submitting an answer");
    match shell.deck.answer(&card.id) {
        Some(Answer::Choice(index)) => card.choices.get(index).map_or_else(String::new, |choice| {
            tr!("Chose ‘{choice}’", choice = choice)
        }),
        Some(Answer::Action(index)) => card.actions.get(index).map_or_else(String::new, |action| {
            tr!("Chose ‘{a0}’", a0 = card.action_label(action))
        }),
        Some(Answer::Free) => tr!("You replied ‘{a0}’", a0 = shell.deck.draft(&card.id)),
        None => tr!("Waiting on you").to_owned(),
    }
}

fn talk(shell: &Shell, only_cards: bool) -> Vec<gpui::Div> {
    let turns = shell
        .workspace
        .first_mate(shell.session.active())
        .filter(|_| !only_cards)
        .map_or_else(Vec::new, |mate| mate.history.clone());
    turns
        .into_iter()
        .enumerate()
        .map(|(index, turn)| {
            let text = line(("turn", index), turn.text).font_family(theme::reading());
            match turn.speaker {
                Speaker::Captain => div().flex().justify_end().child(
                    text.max_w(relative(0.8))
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded(px(14.0))
                        .border_1()
                        .border_color(theme::violet().opacity(0.4))
                        .bg(theme::violet().opacity(0.1)),
                ),
                Speaker::FirstMate => div()
                    .flex()
                    .gap(px(8.0))
                    .child(icon("brand", 14.0, theme::accent()))
                    .child(text.flex_1().min_w_0().text_color(theme::muted())),
            }
        })
        .collect()
}

fn threads(shell: &Shell, cx: &mut Context<Shell>) -> gpui::Div {
    let only_cards = shell.views.cards_only;
    let filter =
        |id: &'static str, label: &str, text: &str, value: bool, cx: &mut Context<Shell>| {
            segment(id, label.to_owned(), text, only_cards == value).on_click(cx.listener(
                move |shell, _, _, cx| {
                    shell.views.cards_only = value;
                    cx.notify();
                },
            ))
        };
    div()
        .flex()
        .gap(px(2.0))
        .child(filter(
            "everything",
            tr!("Everything"),
            tr!("Everything"),
            false,
            cx,
        ))
        .child(filter(
            "cards-only",
            tr!("Cards only"),
            tr!("Cards"),
            true,
            cx,
        ))
}

fn conversation(shell: &Shell, cards: &[Card], cx: &mut Context<Shell>) -> gpui::Div {
    let talk = talk(shell, shell.views.cards_only);
    let rows = shell
        .deck
        .visible(cards)
        .into_iter()
        .enumerate()
        .map(|(index, card)| {
            let state = replied(shell, card);
            button(("thread-card", index), format!("{}, {state}", card.title))
                .justify_start()
                .h(px(36.0))
                .px(px(10.0))
                .border_1()
                .border_color(theme::hairline())
                .child(icon(kind_icon(card.chip), 13.0, chip_color(card.chip)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(size_of(12.5))
                        .child(card.title.clone()),
                )
                .child(mono(state, 11.0).text_color(theme::quiet()))
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.select_card(index, window, cx);
                    shell.show_cards_as(CardView::Stack, window, cx);
                }))
        })
        .collect::<Vec<_>>();
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .id("conversation")
                .min_h(px(320.0))
                .max_h(px(440.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .justify_end()
                .gap(px(10.0))
                .children(talk)
                .children(rows),
        )
        .child(reply(shell))
}

fn put_every(shell: &Shell, cx: &mut Context<Shell>) -> gpui::Stateful<gpui::Div> {
    button("put-every", Command::PutAllAside.accessible_label())
        .h(px(26.0))
        .px(px(10.0))
        .border_1()
        .border_color(theme::hairline())
        .text_size(size_of(12.0))
        .child(tr!("Put every card aside"))
        .child(keycap(shell.keymap.keycap(Command::PutAllAside)))
        .on_click(cx.listener(|shell, _, window, cx| shell.put_all_aside(window, cx)))
}

pub fn stack(shell: &Shell, viewport: Size<Pixels>, cx: &mut Context<Shell>) -> AnyElement {
    let cards = shell.cards();
    let view = shell.deck.view;
    let current = shell.deck.current(&cards);
    let wide = current.is_some_and(|card| card.chip == Chip::Merge) && view == CardView::Stack;
    let least = if wide { CardSize::Wide.width() } else { 0.0 };
    let width = shell
        .deck
        .size()
        .width()
        .max(least)
        .min(f32::from(viewport.width) - 24.0);
    let top = match (wide, shell.deck.maximized()) {
        (true, _) => 8.0,
        (false, true) => 24.0,
        (false, false) => 64.0,
    };
    let reserve = top + 176.0;
    let height = (f32::from(viewport.height) - reserve).max(240.0);
    let trailing = match (current, view) {
        (Some(_), CardView::List) => Some(put_every(shell, cx).into_any_element()),
        (Some(_), CardView::Conversation) => Some(threads(shell, cx).into_any_element()),
        _ => None,
    };
    let top_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .justify_between()
        .child(switcher(shell, cx))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .children(trailing)
                .child(close(cx)),
        );
    let content = match current {
        Some(card) => match view {
            CardView::Stack => sheet(width)
                .child(top_row)
                .child(body(shell, card, height, cx))
                .child(tools(shell, cx))
                .child(pager(shell, &cards, cx)),
            CardView::List => sheet(width)
                .child(top_row)
                .child(list(shell, &cards, cx))
                .children(aside_row(shell, &cards, cx)),
            CardView::Conversation => sheet(width)
                .child(top_row)
                .child(conversation(shell, &cards, cx)),
        },
        None => sheet(width)
            .child(top_row)
            .child(tr!("No decisions or results to review."))
            .children(aside_row(shell, &cards, cx)),
    };
    let edge = |inset: f32, height: f32| {
        div()
            .h(px(height))
            .mx(px(inset))
            .rounded_t(px(height))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::raised().opacity(0.6))
    };
    let stacked = view == CardView::Stack;
    let dialog = control(
        "card-stack",
        Role::Dialog,
        tr!("Cards, {a0} view", a0 = view.name().to_lowercase()),
    )
    .mt(px(top))
    .flex()
    .flex_col()
    .children(stacked.then(|| edge(40.0, 10.0)))
    .children(stacked.then(|| edge(20.0, 12.0)))
    .child(content);
    scrim().child(dialog).into_any_element()
}

fn inline_decision(shell: &Shell, card: &Card, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Renders the inline decision inside the task detail sheet");
    let expanded = shell.command_expanded(&card.id);
    let card_id = card.id.clone();
    let command_block = card
        .command
        .as_ref()
        .filter(|cmd| !cmd.is_empty())
        .map(|cmd| {
            let toggle_label = if expanded {
                tr!("Hide command")
            } else {
                tr!("Show command")
            };
            let toggle_id = SharedString::from(format!("toggle-cmd-{}", card.id));
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    button(toggle_id, toggle_label.to_owned())
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(theme::hairline())
                        .text_size(size_of(11.5))
                        .text_color(theme::muted())
                        .child(toggle_label)
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.toggle_command_expanded(&card_id, cx);
                        })),
                )
                .children(expanded.then(|| {
                    div()
                        .p(px(8.0))
                        .rounded(px(8.0))
                        .bg(theme::void())
                        .border_1()
                        .border_color(theme::hairline())
                        .child(mono(cmd.clone(), 11.5).text_color(theme::text()))
                }))
        });
    let actions = card.actions.iter().enumerate().map(|(index, action)| {
        let label = card.action_label(action).to_owned();
        let cap = hotkey_cap(action.hotkey);
        let id = SharedString::from(format!("inline-action-{index}"));
        let accessible = cap
            .as_deref()
            .map_or_else(|| label.clone(), |cap| labelled(&label, cap));
        button(id, accessible)
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(if action.primary {
                theme::accent()
            } else {
                theme::hairline_strong()
            })
            .text_size(size_of(12.5))
            .child(label)
            .children(cap.map(keycap))
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.act(index, window, cx);
            }))
    });
    div()
        .p(px(12.0))
        .rounded(px(12.0))
        .bg(theme::void().opacity(0.45))
        .border_1()
        .border_color(theme::accent().opacity(0.6))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(div().text_size(size_of(13.0)).child(card.lead.clone()))
                .children(card.risk.as_ref().map(|risk| {
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(theme::hairline_strong())
                        .child(mono(risk.clone(), 10.5).text_color(theme::muted()))
                })),
        )
        .children(command_block)
        .child(div().flex().flex_wrap().gap(px(8.0)).children(actions))
        .into_any_element()
}

pub fn detail(shell: &Shell, key: &str, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Pure task detail sheet rendering");
    let crew = shell
        .workspace
        .first_mate(shell.session.active())
        .and_then(|mate| mate.crew.iter().find(|crew| crew.key == key));
    let body = match crew {
        Some(crew) => {
            let waiting_card = (crew.state == CrewState::Asking)
                .then(|| shell.detail_card(key))
                .flatten();
            let steps = (crew.steps_total > 0).then(|| {
                let bars = (0..crew.steps_total).map(|step| {
                    div()
                        .flex_1()
                        .h(px(4.0))
                        .rounded(px(2.0))
                        .bg(if step < crew.steps_done {
                            theme::accent()
                        } else {
                            theme::track()
                        })
                });
                div().flex().gap(px(3.0)).children(bars)
            });
            let mut facts = Vec::new();
            if !crew.machine.trim().is_empty() {
                facts.push(crew.machine.clone());
            }
            if !crew.elapsed.trim().is_empty() {
                facts.push(crew.elapsed.clone());
            }
            if !crew.files.trim().is_empty() {
                facts.push(crew.files.clone());
            }
            facts.push(tr!("size {a0}", a0 = crew.size.letter()).to_owned());
            let color = state_color(crew.state);
            sheet(560.0)
                .child(div().text_size(size_of(15.0)).child(crew.title.clone()))
                .child(
                    mono(format!("{} · {}", crew.key, crew.provider.name()), 11.5)
                        .text_color(color),
                )
                .children(
                    waiting_card
                        .as_ref()
                        .map(|card| inline_decision(shell, card, cx)),
                )
                .children(
                    (waiting_card.is_none() && !crew.note.trim().is_empty()).then(|| {
                        div()
                            .text_size(size_of(13.5))
                            .text_color(theme::muted())
                            .child(crew.note.clone())
                    }),
                )
                .children(steps)
                .child(mono(facts.join(" · "), 12.0).text_color(theme::quiet()))
                .child(div().flex().justify_end().child(close(cx)))
        }
        None => sheet(560.0)
            .child(tr!("This task is no longer here."))
            .child(close(cx)),
    };
    let dialog = control(
        SharedString::from("task-detail"),
        Role::Dialog,
        tr!("Task {key}", key = key),
    )
    .mt(px(160.0))
    .child(body);
    scrim().child(dialog).into_any_element()
}
