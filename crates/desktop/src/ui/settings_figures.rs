use gpui::{
    AnyElement, IntoElement, ParentElement, Role, SharedString, Styled, div,
    prelude::FluentBuilder, px, relative,
};

use super::common::{control, icon, size_of};
use crate::pages::Figure;
use crate::sources::Visibility;
use crate::theme;

pub fn meter(share: u8, tick: Option<u8>, alert: bool) -> impl IntoElement {
    let fill = if alert {
        theme::ember()
    } else {
        theme::accent()
    };
    div()
        .relative()
        .w_full()
        .h(px(4.0))
        .rounded_full()
        .bg(theme::hover())
        .child(
            div()
                .h_full()
                .w(relative(f32::from(share.min(100)) / 100.0))
                .rounded_full()
                .bg(fill),
        )
        .children(tick.map(|tick| {
            div()
                .absolute()
                .top(px(-3.0))
                .left(relative(f32::from(tick.min(100)) / 100.0))
                .w(px(2.0))
                .h(px(10.0))
                .bg(theme::text())
        }))
}

pub fn steps(share: u8) -> impl IntoElement {
    div()
        .flex()
        .justify_end()
        .gap(px(3.0))
        .children((0..10_u8).map(|step| {
            div()
                .w(px(12.0))
                .h(px(17.0))
                .rounded(px(3.0))
                .bg(if step < share / 10 {
                    theme::accent()
                } else {
                    theme::hover()
                })
        }))
}

fn boxed() -> gpui::Div {
    div()
        .p(px(16.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::surface())
}

fn window(left: &[Visibility], right: &[Visibility]) -> AnyElement {
    let rail = |panels: &[Visibility]| {
        div().w(px(150.0)).flex().flex_col().gap(px(8.0)).children(
            panels
                .iter()
                .filter(|panel| **panel != Visibility::Hidden)
                .map(|panel| {
                    div()
                        .h(px(if *panel == Visibility::Shown {
                            56.0
                        } else {
                            14.0
                        }))
                        .rounded(px(5.0))
                        .border_1()
                        .border_color(theme::hairline_strong())
                        .bg(theme::raised())
                }),
        )
    };
    let count = |panels: &[Visibility]| {
        panels
            .iter()
            .filter(|panel| **panel != Visibility::Hidden)
            .count()
    };
    let spoken = SharedString::from(format!(
        "Window preview: {} panels left, {} panels right",
        count(left),
        count(right)
    ));
    boxed()
        .child(
            control("window-preview", Role::Image, spoken)
                .flex()
                .gap(px(16.0))
                .h(px(180.0))
                .child(rail(left))
                .child(
                    div()
                        .flex_1()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(theme::hairline())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("brand", 32.0, theme::accent())),
                )
                .child(rail(right)),
        )
        .into_any_element()
}

pub fn figure(figure: &Figure) -> AnyElement {
    match figure {
        Figure::Window(left, right) => window(left, right),
    }
}
