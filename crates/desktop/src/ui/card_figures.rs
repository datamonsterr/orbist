use gpui::{IntoElement, ParentElement, Role, Styled, canvas, div, px, svg};

use super::common::{control, icon, mono, size_of};
use super::draw::Brush;
use crate::card::mask;
use crate::model::Provider;
use crate::theme;

pub fn sign_in(agent: Option<Provider>, said: impl IntoElement, wait: &str) -> gpui::Div {
    let color = theme::ember();
    let mark = agent.map(|provider| {
        svg()
            .path(provider.mark_path())
            .size(px(30.0))
            .text_color(color)
    });
    div()
        .flex()
        .items_center()
        .gap(px(18.0))
        .child(
            div()
                .flex_none()
                .size(px(64.0))
                .rounded_full()
                .border_1()
                .border_dashed()
                .border_color(color.opacity(0.6))
                .flex()
                .items_center()
                .justify_center()
                .children(mark),
        )
        .child(
            div().flex().flex_col().gap(px(6.0)).child(said).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(size_of(12.5))
                    .text_color(theme::quiet())
                    .child(icon("clock", 13.0, theme::quiet()))
                    .child(wait.to_owned()),
            ),
        )
}

pub fn log(lines: &[String], said: impl IntoElement) -> gpui::Div {
    let color = |line: &str| match line.chars().next() {
        Some('$') => theme::muted(),
        Some('✕') => theme::lava(),
        _ => theme::quiet(),
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme::hairline())
                .bg(theme::void())
                .children(
                    lines
                        .iter()
                        .map(|line| mono(mask(line), 11.5).text_color(color(line))),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon("shield", 13.0, theme::muted()))
                .child(said),
        )
}

const WIDTH: f32 = 560.0;

pub fn timeline(lead: &str, stuck: &str) -> gpui::Div {
    let (before, after) = lead.split_once(stuck).unwrap_or((lead, ""));
    let line = canvas(
        |_, _, _| (),
        |bounds, (), window, _| {
            let scale = f32::from(bounds.size.width) / WIDTH;
            let at = |x: f32| x * scale;
            let solid = |width, color| Brush::solid(bounds.origin, width, color);
            solid(2.0, theme::muted()).polyline(
                &[(at(16.0), 22.0), (at(300.0), 22.0)],
                false,
                window,
            );
            let silent = Brush {
                dashes: &[3.0, 6.0],
                ..solid(2.0, theme::lava().opacity(0.6))
            };
            silent.polyline(&[(at(300.0), 22.0), (at(544.0), 22.0)], false, window);
            for x in [16.0, 86.0, 170.0, 240.0] {
                solid(1.0, theme::muted()).disc((at(x), 22.0), 4.0, window);
            }
            solid(2.0, theme::lava()).polyline(
                &[(at(300.0), 8.0), (at(300.0), 36.0)],
                false,
                window,
            );
            solid(1.5, theme::ember()).circle((at(544.0), 22.0), 5.0, window);
        },
    )
    .w_full()
    .h(px(44.0));
    let mark = |text: &str, color| mono(text.to_owned(), 10.0).text_color(color);
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            control("lead", Role::Label, lead.to_owned())
                .flex()
                .items_center()
                .gap(px(4.0))
                .text_size(size_of(14.0))
                .child(before.to_owned())
                .child(mono(stuck.to_owned(), 13.0).text_color(theme::lava()))
                .child(after.to_owned()),
        )
        .child(line)
        .child(
            div()
                .flex()
                .justify_between()
                .child(mark(tr!("started"), theme::quiet()))
                .child(mark(tr!("last activity"), theme::lava()))
                .child(mark(tr!("now"), theme::ember())),
        )
}
