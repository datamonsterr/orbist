use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, canvas, div, prelude::FluentBuilder, px, relative,
};

use super::Shell;
use super::common::{button, control, heading, icon, mono, size_of};
use super::draw::Brush;
use crate::pages::{Figure, Intent, WEEK};
use crate::sources::{Spend, THEMES, Visibility};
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

fn themes(picked: usize, cx: &mut Context<Shell>) -> AnyElement {
    let swatches = [
        (0x05_07_0d, 0x7f_dc_ff),
        (0xf2_f5_fb, 0x2b_8f_c0),
        (0x1a_1b_26, 0x7a_a2_f7),
        (0x28_2a_36, 0xbd_93_f9),
        (0x1e_1e_2e, 0x89_b4_fa),
        (0x6b_73_85, 0x7f_dc_ff),
    ];
    let tiles = THEMES
        .iter()
        .zip(swatches)
        .enumerate()
        .map(|(index, (name, (back, mark)))| {
            let current = index == picked;
            button(("theme", index), format!("Theme: {name}"))
                .flex_col()
                .items_start()
                .gap(px(8.0))
                .w(px(244.0))
                .p(px(10.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(if current {
                    theme::accent()
                } else {
                    theme::hairline()
                })
                .child(
                    div()
                        .w_full()
                        .h(px(72.0))
                        .rounded(px(8.0))
                        .bg(gpui::rgb(back))
                        .flex()
                        .flex_col()
                        .justify_end()
                        .p(px(10.0))
                        .child(
                            div()
                                .w(px(56.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(gpui::rgb(mark)),
                        ),
                )
                .child(div().text_size(size_of(13.0)).child(*name))
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.run_setting(&Intent::Theme(index), window, cx);
                }))
        });
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(div().flex().flex_wrap().gap(px(8.0)).children(tiles))
        .child(
            div()
                .text_size(size_of(12.5))
                .text_color(theme::quiet())
                .child("Dark is the only theme drawn so far"),
        )
        .into_any_element()
}

fn readouts(values: &[(String, String)]) -> AnyElement {
    boxed()
        .flex()
        .flex_wrap()
        .gap(px(16.0))
        .children(values.iter().enumerate().map(|(index, (label, value))| {
            control(("readout", index), Role::Group, format!("{label}: {value}"))
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(heading(label))
                .child(mono(value.clone(), 20.0))
        }))
        .into_any_element()
}

fn days(spends: &[Spend]) -> AnyElement {
    let last = spends.len().saturating_sub(1);
    boxed()
        .flex()
        .items_end()
        .gap(px(6.0))
        .h(px(180.0))
        .children(spends.iter().enumerate().map(|(index, spend)| {
            control(
                ("day", index),
                Role::Image,
                format!("{}: {}", spend.label, spend.amount),
            )
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .justify_end()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .w_full()
                    .h(px(f32::from(spend.share) * 1.2))
                    .rounded(px(3.0))
                    .bg(if index == last {
                        theme::accent()
                    } else {
                        theme::idle()
                    }),
            )
            .child(mono(spend.label.clone(), 11.0).text_color(theme::quiet()))
        }))
        .into_any_element()
}

fn shares(spends: &[Spend]) -> AnyElement {
    let color = |index: usize| {
        if index == 0 {
            theme::accent()
        } else {
            theme::idle()
        }
    };
    boxed()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .gap(px(2.0))
                .h(px(12.0))
                .children(spends.iter().enumerate().map(|(index, spend)| {
                    div()
                        .h_full()
                        .w(relative(f32::from(spend.share) / 100.0))
                        .rounded(px(3.0))
                        .bg(color(index))
                })),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(20.0))
                .children(spends.iter().enumerate().map(|(index, spend)| {
                    control(
                        ("share", index),
                        Role::Label,
                        format!("{}: {}", spend.label, spend.amount),
                    )
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(size_of(13.0))
                    .child(div().size(px(8.0)).rounded(px(2.0)).bg(color(index)))
                    .child(spend.label.clone())
                    .child(mono(format!("{}%", spend.share), 12.0).text_color(theme::quiet()))
                })),
        )
        .into_any_element()
}

fn week(time: &str, chosen: [bool; 7]) -> AnyElement {
    let runs: Vec<_> = WEEK
        .iter()
        .zip(chosen)
        .filter(|(_, runs)| *runs)
        .map(|(day, _)| *day)
        .collect();
    let spoken = format!("Runs on {} at {time}", runs.join(", "));
    control("week", Role::Image, spoken)
        .flex()
        .gap(px(8.0))
        .children(WEEK.iter().zip(chosen).map(|(day, runs)| {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .py(px(12.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme::hairline())
                .bg(theme::surface())
                .child(heading(day.get(..3).unwrap_or(day)))
                .child(div().size(px(8.0)).rounded_full().bg(if runs {
                    theme::accent()
                } else {
                    theme::hover()
                }))
                .child(mono(
                    if runs {
                        time.to_owned()
                    } else {
                        "–".to_owned()
                    },
                    11.0,
                ))
        }))
        .into_any_element()
}

fn hub(nodes: &[(String, String)]) -> AnyElement {
    let places: Vec<(f32, f32)> = (0..nodes.len())
        .map(|index| match index {
            0 => (340.0, 80.0),
            1 => (90.0, 100.0),
            2 => (590.0, 60.0),
            3 => (590.0, 140.0),
            _ => (90.0, 40.0),
        })
        .collect();
    let lines = places.clone();
    let wires = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let dim = Brush::solid(bounds.origin, 1.0, theme::hairline_strong());
            for spot in lines.iter().skip(1) {
                dim.polyline(
                    &[(380.0, 92.0), (spot.0 + 40.0, spot.1 + 12.0)],
                    false,
                    window,
                );
            }
        },
    )
    .absolute()
    .size_full();
    let names: Vec<_> = nodes.iter().map(|(name, _)| name.as_str()).collect();
    let spoken = format!("Topology: {}", names.join(", "));
    let marks = nodes
        .iter()
        .zip(places)
        .enumerate()
        .map(|(index, ((name, status), (x, y)))| {
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(80.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .bg(theme::surface())
                .child(icon(
                    "monitor",
                    26.0,
                    if index == 0 {
                        theme::accent()
                    } else {
                        theme::muted()
                    },
                ))
                .child(div().text_size(size_of(11.5)).child(name.clone()))
                .when(status.starts_with("Updating"), |mark| {
                    mark.child(
                        div()
                            .text_size(size_of(11.0))
                            .text_color(theme::ember())
                            .child(status.clone()),
                    )
                })
        });
    boxed()
        .flex()
        .justify_center()
        .child(
            control("topology", Role::Image, spoken)
                .relative()
                .w(px(720.0))
                .h(px(210.0))
                .child(wires)
                .children(marks),
        )
        .into_any_element()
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

pub fn figure(figure: &Figure, cx: &mut Context<Shell>) -> AnyElement {
    match figure {
        Figure::Themes(picked) => themes(*picked, cx),
        Figure::Readouts(values) => readouts(values),
        Figure::Days(spends) => days(spends),
        Figure::Shares(spends) => shares(spends),
        Figure::Week(time, chosen) => week(time, *chosen),
        Figure::Hub(nodes) => hub(nodes),
        Figure::Window(left, right) => window(left, right),
    }
}
