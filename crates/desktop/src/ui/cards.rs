use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, px, relative,
};
use gpui_component::input::Input;

use super::Shell;
use super::common::{button, control, keycap, mono, size_of};
use super::search_panel::scrim;
use super::stage::state_color;
use crate::card::{Action, Card, Chip, Figure, Hotkey, StepState, Tone, mask};
use crate::deck::{Answer, CardView};
use crate::keys::{Command, keycap_for, labelled, primary_keystroke};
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

fn tone_color(tone: Tone) -> gpui::Hsla {
    match tone {
        Tone::Plain => theme::muted(),
        Tone::Accent => theme::accent(),
        Tone::Ember => theme::ember(),
        Tone::Lava => theme::lava(),
    }
}

fn chip_color(chip: Chip) -> gpui::Hsla {
    match chip {
        Chip::Attention => theme::lava(),
        Chip::Ended | Chip::Past => theme::quiet(),
        _ => theme::accent(),
    }
}

fn line(id: impl Into<gpui::ElementId>, text: String) -> gpui::Stateful<gpui::Div> {
    control(id, Role::Label, text.clone())
        .text_size(size_of(13.0))
        .child(text)
}

fn head(card: &Card) -> gpui::Div {
    let color = chip_color(card.chip);
    div()
        .flex()
        .items_start()
        .gap(px(10.0))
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
        .child(
            div()
                .flex_none()
                .text_size(size_of(10.5))
                .text_color(color)
                .child(card.chip.label().to_uppercase()),
        )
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

fn figure_body(figure: &Figure) -> Vec<AnyElement> {
    let color = |highlight: bool| {
        if highlight {
            theme::accent()
        } else {
            theme::hairline_strong()
        }
    };
    match figure {
        Figure::None => Vec::new(),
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
                .child(bar(format!("Before: {before}"), color(false), 0).flex_1())
                .child(bar(format!("After: {after}"), color(true), 1).flex_1())
                .into_any_element(),
        ],
        Figure::Tradeoff { options, .. } => {
            let spots = options.iter().map(|spot| {
                div()
                    .absolute()
                    .left(relative(spot.x * 0.75))
                    .top(px((1.0 - spot.y) * 96.0))
                    .text_size(size_of(11.0))
                    .child(format!("• {}", spot.label))
            });
            vec![
                div()
                    .relative()
                    .h(px(120.0))
                    .border_l_1()
                    .border_b_1()
                    .border_color(theme::hairline_strong())
                    .children(spots)
                    .into_any_element(),
            ]
        }
        Figure::Prototype { controls, .. } => vec![
            div()
                .flex()
                .gap(px(8.0))
                .children(
                    controls
                        .iter()
                        .enumerate()
                        .map(|(index, name)| bar(name.clone(), color(index == 0), index)),
                )
                .into_any_element(),
        ],
        Figure::Motion { millis, .. } => vec![
            div()
                .h(px(3.0))
                .w(relative(
                    f32::from(u16::try_from(*millis).unwrap_or(u16::MAX)) / 720.0,
                ))
                .bg(theme::accent())
                .into_any_element(),
        ],
        Figure::Command { shell, done_when } => vec![
            bar(mask(shell), color(true), 0)
                .font_family(theme::MONO)
                .into_any_element(),
            line("done-when", done_when.clone())
                .text_color(theme::quiet())
                .into_any_element(),
        ],
    }
}

fn figure(card: &Card) -> Option<AnyElement> {
    if card.figure == Figure::None {
        return None;
    }
    let caption = card.figure.spoken().into_iter().next().unwrap_or_default();
    let captioned = !matches!(
        card.figure,
        Figure::Command { .. } | Figure::BeforeAfter { .. }
    );
    Some(
        control(
            "figure",
            Role::Figure,
            format!("Figure: {}", card.figure.kind()),
        )
        .flex()
        .flex_col()
        .gap(px(6.0))
        .p(px(10.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::hairline())
        .children(captioned.then(|| line("caption", caption).text_color(theme::quiet())))
        .children(figure_body(&card.figure))
        .into_any_element(),
    )
}

fn choices(card: &Card, chosen: Option<Answer>, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    card.choices
        .iter()
        .enumerate()
        .map(|(index, choice)| {
            let cap = keycap_for(&primary_keystroke(&(index + 1).to_string()));
            let picked = chosen == Some(Answer::Choice(index));
            button(("choice", index), labelled(choice, &cap))
                .aria_selected(picked)
                .justify_between()
                .h(px(30.0))
                .px(px(10.0))
                .border_1()
                .border_color(if picked {
                    theme::accent()
                } else {
                    theme::hairline()
                })
                .text_size(size_of(13.0))
                .child(choice.clone())
                .child(keycap(cap))
                .on_click(cx.listener(move |shell, _, _, cx| shell.choose(index, cx)))
                .into_any_element()
        })
        .collect()
}

fn details(shell: &Shell, card: &Card, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    card.details
        .iter()
        .enumerate()
        .map(|(index, detail)| {
            let open = shell.deck.detail_open(&card.id, index);
            let verb = if open { "hide" } else { "show" };
            let toggle = button(
                ("detail", index),
                format!("{}, {verb} details", detail.label),
            )
            .justify_start()
            .text_size(size_of(12.5))
            .text_color(theme::muted())
            .child(if open { "▾" } else { "▸" })
            .child(detail.label.clone())
            .on_click(cx.listener(move |shell, _, _, cx| shell.toggle_detail(index, cx)));
            let lines = open.then(|| {
                detail
                    .lines
                    .iter()
                    .enumerate()
                    .map(move |(position, text)| {
                        line(("detail-line", index * 100 + position), mask(text))
                            .pl(px(16.0))
                            .font_family(theme::MONO)
                    })
            });
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(toggle)
                .children(lines.into_iter().flatten())
                .into_any_element()
        })
        .collect()
}

fn action_button(
    index: usize,
    action: &Action,
    inert: bool,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let cap = hotkey_cap(action.hotkey);
    let label = cap
        .as_ref()
        .map_or_else(|| action.label.clone(), |cap| labelled(&action.label, cap));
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
        .child(action.label.clone())
        .children(cap.map(keycap))
        .on_click(cx.listener(move |shell, _, window, cx| shell.act(index, window, cx)))
        .into_any_element()
}

fn tool(
    id: &'static str,
    name: &str,
    cap: Option<String>,
    cx: &mut Context<Shell>,
    run: fn(&mut Shell, &mut gpui::Window, &mut Context<Shell>),
) -> AnyElement {
    let label = cap
        .as_ref()
        .map_or_else(|| name.to_owned(), |cap| labelled(name, cap));
    button(id, label)
        .h(px(26.0))
        .px(px(6.0))
        .text_size(size_of(11.5))
        .text_color(theme::muted())
        .child(name.to_owned())
        .children(cap.map(keycap))
        .on_click(cx.listener(move |shell, _, window, cx| run(shell, window, cx)))
        .into_any_element()
}

fn tools(shell: &Shell, cx: &mut Context<Shell>) -> gpui::Div {
    let cap = |command| Some(shell.keymap.keycap(command));
    let size = if shell.deck.maximized() {
        "Smaller"
    } else {
        "Maximize"
    };
    div()
        .flex()
        .flex_wrap()
        .gap(px(4.0))
        .child(tool(
            "find-in-card",
            "Find in this card",
            cap(Command::FindInCard),
            cx,
            |shell, _, cx| shell.set_notice(Some("Find in this card".to_owned()), cx),
        ))
        .child(tool(
            "point-at",
            "Point at a part",
            cap(Command::PointAt),
            cx,
            |shell, _, cx| shell.set_notice(Some("Point at a part".to_owned()), cx),
        ))
        .child(tool("maximize", size, None, cx, |shell, _, cx| {
            shell.deck.toggle_maximized();
            cx.notify();
        }))
        .child(tool(
            "put-aside",
            "Put aside",
            cap(Command::PutAside),
            cx,
            Shell::put_aside,
        ))
}

fn switcher(shell: &Shell, cx: &mut Context<Shell>) -> gpui::Div {
    let views = CardView::ALL.into_iter().enumerate().map(|(index, view)| {
        let current = shell.deck.view == view;
        button(view.name(), format!("{} view", view.name()))
            .role(Role::Tab)
            .aria_selected(current)
            .h(px(26.0))
            .px(px(10.0))
            .bg(if current {
                theme::hover()
            } else {
                theme::clear()
            })
            .text_size(size_of(12.0))
            .child(view.name())
            .child(keycap(keycap_for(&format!("alt-{}", index + 1))))
            .on_click(cx.listener(move |shell, _, _, cx| shell.show_cards_as(view, cx)))
    });
    div().flex().justify_center().gap(px(2.0)).children(views)
}

fn body(shell: &Shell, card: &Card, cx: &mut Context<Shell>) -> gpui::Stateful<gpui::Div> {
    let chosen = shell.deck.answer(&card.id);
    let inert = shell.deck.inert(card);
    let outcome = match chosen {
        Some(Answer::Choice(index)) => card
            .choices
            .get(index)
            .map(|choice| format!("Chosen: {choice}")),
        Some(Answer::Action(index)) => card
            .actions
            .get(index)
            .map(|action| format!("Chosen: {}", action.label)),
        Some(Answer::Free) => Some(format!("Answered: {}", shell.deck.draft(&card.id))),
        None => None,
    };
    let facts = card.facts.iter().enumerate().map(|(index, fact)| {
        line(("fact", index), fact.spoken())
            .font_family(theme::MONO)
            .text_color(tone_color(fact.tone))
    });
    let actions = card
        .actions
        .iter()
        .enumerate()
        .rev()
        .map(|(index, action)| action_button(index, action, inert, cx))
        .collect::<Vec<_>>();
    div()
        .id("card-body")
        .flex()
        .flex_col()
        .gap(px(10.0))
        .max_h(px(if shell.deck.maximized() { 760.0 } else { 560.0 }))
        .overflow_y_scroll()
        .child(head(card))
        .children(
            (!card.lead.is_empty())
                .then(|| line("lead", mask(&card.lead)).text_color(theme::muted())),
        )
        .child(div().flex().flex_wrap().gap(px(12.0)).children(facts))
        .children(figure(card))
        .children(choices(card, chosen, cx))
        .children((!inert).then(|| {
            control("free-answer", Role::Group, "Your own answer")
                .h(px(34.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme::hairline())
                .child(Input::new(&shell.reply).appearance(false))
        }))
        .children(details(shell, card, cx))
        .children(outcome.map(|text| line("outcome", text).text_color(theme::accent())))
        .children(inert.then(|| {
            line("inert", "Nothing more to do on this card".to_owned()).text_color(theme::quiet())
        }))
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(px(8.0))
                .children(actions),
        )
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
    let count = format!("Card {} of {total}", position + 1);
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(turn("previous-card", "Previous card", "←", -1, cx))
        .child(line("count", count).font_family(theme::MONO))
        .child(turn("next-card", "Next card", "→", 1, cx))
        .children((unseen > 0).then(|| {
            line("unseen", format!("{unseen} new"))
                .px(px(8.0))
                .rounded_full()
                .border_1()
                .border_color(theme::accent())
                .text_color(theme::accent())
        }))
        .child(close(cx))
}

fn list(shell: &Shell, cards: &[Card], cx: &mut Context<Shell>) -> gpui::Stateful<gpui::Div> {
    let position = shell.deck.position(cards);
    let rows = shell
        .deck
        .visible(cards)
        .into_iter()
        .enumerate()
        .map(|(index, card)| {
            button(("list-row", index), format!("List row: {}", card.title))
                .role(Role::ListBoxOption)
                .aria_selected(index == position)
                .justify_between()
                .h(px(30.0))
                .px(px(8.0))
                .bg(if index == position {
                    theme::hover()
                } else {
                    theme::clear()
                })
                .text_size(size_of(12.5))
                .child(card.title.clone())
                .child(mono(card.chip.label(), 11.0).text_color(chip_color(card.chip)))
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.select_card(index, window, cx);
                }))
        })
        .collect::<Vec<_>>();
    div()
        .id("card-list")
        .max_h(px(150.0))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .children(rows)
}

fn conversation(shell: &Shell) -> gpui::Stateful<gpui::Div> {
    let turns = shell
        .workspace
        .first_mate(shell.session.active())
        .map_or_else(Vec::new, |mate| mate.history.clone());
    div()
        .id("conversation")
        .max_h(px(150.0))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .children(
            turns
                .into_iter()
                .enumerate()
                .map(|(index, turn)| line(("turn", index), turn.text).text_color(theme::muted())),
        )
}

pub fn stack(shell: &Shell, viewport: f32, cx: &mut Context<Shell>) -> AnyElement {
    let cards = shell.cards();
    let width = 560.0_f32.min(viewport - 24.0);
    let content = match shell.deck.current(&cards) {
        Some(card) => {
            let view = shell.deck.view;
            sheet(width)
                .children((view == CardView::List).then(|| list(shell, &cards, cx)))
                .children((view == CardView::Conversation).then(|| conversation(shell)))
                .child(body(shell, card, cx))
                .child(tools(shell, cx))
                .child(pager(shell, &cards, cx))
        }
        None => sheet(width)
            .child("No decisions or results to review.")
            .child(close(cx)),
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
    let stacked = shell.deck.view == CardView::Stack;
    let dialog = control(
        "card-stack",
        Role::Dialog,
        format!("Cards, {} view", shell.deck.view.name().to_lowercase()),
    )
    .mt(px(64.0))
    .flex()
    .flex_col()
    .child(switcher(shell, cx))
    .children(stacked.then(|| edge(40.0, 10.0)))
    .children(stacked.then(|| edge(20.0, 12.0)))
    .child(content);
    scrim().child(dialog).into_any_element()
}

pub fn detail(shell: &Shell, key: &str, cx: &mut Context<Shell>) -> AnyElement {
    let crew = shell
        .workspace
        .first_mate(shell.session.active())
        .and_then(|mate| mate.crew.iter().find(|crew| crew.key == key));
    let body = match crew {
        Some(crew) => {
            let steps = (0..crew.steps_total).map(|step| {
                div()
                    .flex_1()
                    .h(px(4.0))
                    .rounded(px(2.0))
                    .bg(if step < crew.steps_done {
                        theme::accent()
                    } else {
                        theme::hover()
                    })
            });
            let color = state_color(crew.state);
            sheet(560.0)
                .child(div().text_size(size_of(15.0)).child(crew.title.clone()))
                .child(
                    mono(format!("{} · {}", crew.key, crew.provider.name()), 11.5)
                        .text_color(color),
                )
                .child(
                    div()
                        .text_size(size_of(13.5))
                        .text_color(theme::muted())
                        .child(crew.note.clone()),
                )
                .child(div().flex().gap(px(3.0)).children(steps))
                .child(
                    mono(
                        format!(
                            "{} · {} · {} · size {}",
                            crew.machine,
                            crew.elapsed,
                            crew.files,
                            crew.size.letter()
                        ),
                        12.0,
                    )
                    .text_color(theme::quiet()),
                )
                .child(div().flex().justify_end().child(close(cx)))
        }
        None => sheet(560.0)
            .child("This task is no longer here.")
            .child(close(cx)),
    };
    let dialog = control(
        SharedString::from("task-detail"),
        Role::Dialog,
        format!("Task {key}"),
    )
    .mt(px(160.0))
    .child(body);
    scrim().child(dialog).into_any_element()
}
