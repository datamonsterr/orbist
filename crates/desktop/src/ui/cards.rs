use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled, div,
    px, svg,
};

use super::Shell;
use super::common::{button, control, keycap, mono};
use super::search_panel::scrim;
use super::stage::state_color;
use crate::keys::{Command, labelled};
use crate::model::{CrewState, Crewmate};
use crate::theme;

fn chip(state: CrewState) -> &'static str {
    match state {
        CrewState::Asking => "Decision",
        CrewState::Failed => "Attention",
        CrewState::Landed => "Note",
        CrewState::Queued | CrewState::Working => "Task",
    }
}

fn head(crew: &Crewmate) -> gpui::Div {
    let color = state_color(crew.state);
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .flex_none()
                .size(px(28.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(color)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .path(crew.provider.mark_path())
                        .size(px(16.0))
                        .text_color(color),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(div().text_size(px(15.0)).child(crew.title.clone()))
                .child(
                    mono(format!("{} · {}", crew.key, crew.provider.name()), 11.5)
                        .text_color(theme::quiet()),
                ),
        )
        .child(
            div()
                .text_size(px(10.5))
                .text_color(color)
                .child(chip(crew.state).to_uppercase()),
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
        .gap(px(12.0))
}

fn close(cx: &mut Context<Shell>) -> AnyElement {
    button("close-card", Command::Dismiss.accessible_label())
        .p(px(4.0))
        .child(keycap(Command::Dismiss.keycap()))
        .on_click(cx.listener(|shell, _, window, cx| shell.dismiss(window, cx)))
        .into_any_element()
}

pub fn stack(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let cards = shell.workspace.cards(shell.session.active());
    let body = if let Some(card) = cards.get(shell.card_index) {
        let action = card.state.primary_action();
        let turn =
            |id: &'static str, label: &str, keys: &str, delta: isize, cx: &mut Context<Shell>| {
                button(id, labelled(label, keys))
                    .p(px(4.0))
                    .child(keycap(keys.to_owned()))
                    .on_click(cx.listener(move |shell, _, _, cx| shell.move_item(delta, cx)))
            };
        sheet(520.0)
            .child(head(card))
            .child(
                div()
                    .text_size(px(13.5))
                    .text_color(theme::muted())
                    .child(card.note.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(turn("previous-card", "Previous card", "←", -1, cx))
                            .child(mono(
                                format!("{} / {}", shell.card_index + 1, cards.len()),
                                11.5,
                            ))
                            .child(turn("next-card", "Next card", "→", 1, cx))
                            .child(close(cx)),
                    )
                    .child(
                        button("card-action", labelled(action, &Command::Open.keycap()))
                            .h(px(34.0))
                            .px(px(14.0))
                            .rounded(px(10.0))
                            .border_1()
                            .border_color(theme::accent())
                            .bg(theme::accent_wash())
                            .text_size(px(13.0))
                            .child(action)
                            .child(keycap(Command::Open.keycap())),
                    ),
            )
    } else {
        sheet(520.0)
            .child("No decisions or results to review.")
            .child(close(cx))
    };
    let shell_body = control("card-stack", Role::Dialog, "Cards, stack view")
        .mt(px(220.0))
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(12.0))
                .mx(px(40.0))
                .rounded_t(px(12.0))
                .border_1()
                .border_color(theme::hairline_faint())
                .bg(theme::raised().opacity(0.5)),
        )
        .child(
            div()
                .h(px(14.0))
                .mx(px(20.0))
                .rounded_t(px(14.0))
                .border_1()
                .border_color(theme::hairline())
                .bg(theme::raised().opacity(0.8)),
        )
        .child(body);
    scrim().child(shell_body).into_any_element()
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
            sheet(560.0)
                .child(head(crew))
                .child(
                    div()
                        .text_size(px(13.5))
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
    let dialog = control("task-detail", Role::Dialog, format!("Task {key}"))
        .mt(px(160.0))
        .child(body);
    scrim().child(dialog).into_any_element()
}
