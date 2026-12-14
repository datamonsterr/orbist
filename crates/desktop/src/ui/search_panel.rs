use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::input::Input;

use super::Shell;
use super::common::{button, control, heading, keycap, mono};
use crate::keys::{Command, labelled};
use crate::theme;

pub fn scrim() -> gpui::Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .bg(theme::scrim())
        .flex()
        .items_start()
        .justify_center()
}

fn hints() -> gpui::Div {
    let hint = |keys: String, text: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(keycap(keys))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme::quiet())
                    .child(text),
            )
    };
    div()
        .flex()
        .flex_none()
        .gap(px(16.0))
        .px(px(16.0))
        .py(px(10.0))
        .border_t_1()
        .border_color(theme::hairline())
        .child(hint("↑ ↓".to_owned(), "move"))
        .child(hint(Command::Open.keycap(), "open"))
        .child(hint(Command::Dismiss.keycap(), "close"))
}

fn results(shell: &Shell, cx: &mut Context<Shell>) -> gpui::Stateful<gpui::Div> {
    let mut index = 0;
    let mut list = div()
        .id("search-results")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&shell.results_scroll)
        .gap(px(2.0))
        .p(px(10.0));
    for group in shell.groups(cx) {
        list = list.child(
            div()
                .flex_none()
                .px(px(10.0))
                .pt(px(10.0))
                .pb(px(4.0))
                .child(heading(group.title)),
        );
        for entry in group.entries {
            let position = index;
            index += 1;
            let selected = position == shell.selected_result;
            let label = match &entry.keycap {
                Some(keys) => labelled(&entry.title, keys),
                None => entry.title.clone(),
            };
            let chosen = entry.clone();
            let mut row = button(("result", position), label)
                .role(Role::ListBoxOption)
                .aria_selected(selected)
                .justify_between()
                .flex_none()
                .h(px(34.0))
                .px(px(10.0))
                .text_size(px(13.5))
                .bg(if selected {
                    theme::hover()
                } else {
                    theme::clear()
                })
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.run_entry(&chosen, window, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(if entry.refused.is_some() {
                            theme::quiet()
                        } else {
                            theme::text()
                        })
                        .child(entry.title.clone()),
                )
                .child(mono(entry.detail.clone(), 11.5).text_color(theme::quiet()));
            if let Some(reason) = &entry.refused {
                row = row.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme::ember())
                        .child(reason.clone()),
                );
            }
            if let Some(keys) = &entry.keycap {
                row = row.child(keycap(keys.clone()));
            }
            list = list.child(row);
        }
    }
    list
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let panel = control("search-panel", Role::Dialog, "Search")
        .w(px(760.0))
        .mt(px(96.0))
        .max_h(px(720.0))
        .overflow_hidden()
        .rounded(px(16.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::surface())
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(52.0))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(10.0))
                .px(px(16.0))
                .border_b_1()
                .border_color(theme::hairline())
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(&shell.query).appearance(false)),
                )
                .child(
                    button("close-search", Command::Dismiss.accessible_label())
                        .p(px(4.0))
                        .child(keycap(Command::Dismiss.keycap()))
                        .on_click(cx.listener(|shell, _, window, cx| shell.dismiss(window, cx))),
                ),
        )
        .child(results(shell, cx))
        .child(hints());
    scrim().child(panel).into_any_element()
}
