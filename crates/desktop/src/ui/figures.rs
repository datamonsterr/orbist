use std::f32::consts::TAU;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, canvas, div, px, relative,
};

use super::common::{button, control, mono, size_of};
use super::draw::Brush;
use super::{Motion, Shell};
use crate::card::{Card, Fact, Tone, mask};
use crate::theme;

const SPEEDS: [(u16, &str); 5] = [
    (2600, "2.6s"),
    (2200, "2.2s"),
    (1800, "1.8s"),
    (1400, "1.4s"),
    (1000, "1.0s"),
];
const AXES: [&str; 5] = ["Behavior", "Blast radius", "Reversibility", "Tests", "Data"];

pub fn speed_name(speed: usize) -> &'static str {
    SPEEDS.get(speed).map_or("1.8s", |speed| speed.1)
}

pub fn tone_color(tone: Tone) -> gpui::Hsla {
    match tone {
        Tone::Plain => theme::muted(),
        Tone::Accent => theme::accent(),
        Tone::Ember => theme::ember(),
        Tone::Lava => theme::lava(),
    }
}

fn caps(text: &str) -> gpui::Div {
    div()
        .text_size(size_of(10.5))
        .text_color(theme::quiet())
        .child(text.to_uppercase())
}

fn corner(index: u16, reach: f32) -> (f32, f32) {
    let angle = TAU * f32::from(index) / 5.0 - TAU / 4.0;
    (100.0 + reach * angle.cos(), 62.0 + reach * angle.sin())
}

pub fn radar(card: &Card) -> AnyElement {
    let risk = card
        .facts
        .iter()
        .find(|fact| fact.label == "Risk")
        .map_or_else(String::new, |fact| fact.value.clone());
    let level = match risk.as_str() {
        "Low" => 0.3,
        "Medium" => 0.6,
        _ => 0.9,
    };
    let shape = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let ring = |reach: f32| (0..5).map(|index| corner(index, reach)).collect::<Vec<_>>();
            let web = Brush::solid(bounds.origin, 1.0, theme::hairline_strong());
            web.polyline(&ring(40.0), true, window);
            web.polyline(&ring(20.0), true, window);
            for index in 0..5 {
                web.polyline(&[(100.0, 62.0), corner(index, 40.0)], false, window);
            }
            let spread = [1.0, 0.8, 0.9, 0.55, 0.45];
            let points: Vec<_> = (0..5)
                .zip(spread)
                .map(|(index, weight)| corner(index, 40.0 * level * weight + 4.0))
                .collect();
            Brush::solid(bounds.origin, 2.0, theme::accent()).polyline(&points, true, window);
        },
    )
    .absolute()
    .size_full();
    let labels = (0..5).zip(AXES).map(|(index, name)| {
        let (x, y) = corner(index, 57.0);
        mono(crate::locale::shown(name), 9.0)
            .absolute()
            .left(px(x - match index {
                1 => 14.0,
                4 => 46.0,
                _ => 30.0,
            }))
            .top(px(y - 6.0))
            .w(px(60.0))
            .flex()
            .justify_center()
            .text_color(theme::quiet())
    });
    control(
        "radar",
        Role::Figure,
        tr!("Risk radar: {risk} risk", risk = risk),
    )
    .relative()
    .flex_none()
    .w(px(200.0))
    .h(px(124.0))
    .mr(px(12.0))
    .child(shape)
    .children(labels)
    .into_any_element()
}

fn meter(fact: &Fact) -> AnyElement {
    if let Some((done, total)) = fact
        .value
        .split_once(" / ")
        .and_then(|(done, total)| Some((done.parse::<u8>().ok()?, total.parse::<u8>().ok()?)))
    {
        return div()
            .flex()
            .gap(px(2.0))
            .children((0..total.min(16)).map(|index| {
                div().size(px(6.0)).rounded_full().bg(if index < done {
                    theme::accent()
                } else {
                    theme::track()
                })
            }))
            .into_any_element();
    }
    if let Some(level) = ["Low", "Medium", "High"]
        .iter()
        .position(|name| fact.label == "Risk" && fact.value == *name)
    {
        return div()
            .flex()
            .gap(px(3.0))
            .children((0..3).map(|index| {
                div()
                    .flex_1()
                    .h(px(4.0))
                    .rounded(px(2.0))
                    .bg(if index <= level {
                        tone_color(fact.tone)
                    } else {
                        theme::track()
                    })
            }))
            .into_any_element();
    }
    match counts(&fact.value) {
        Some((added, removed)) if removed > 0.0 => {
            split_bar(added, removed, added + removed, false)
        }
        _ => div().h(px(4.0)).into_any_element(),
    }
}

pub fn stats(card: &Card) -> AnyElement {
    let cells = card.facts.iter().enumerate().map(|(index, fact)| {
        let cell = control(("fact", index), Role::Label, fact.spoken())
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .px(px(12.0))
            .py(px(8.0))
            .child(caps(&fact.label))
            .child(
                mono(mask(&fact.value), 16.0).text_color(if fact.tone == Tone::Plain {
                    theme::text()
                } else {
                    tone_color(fact.tone)
                }),
            )
            .child(meter(fact));
        if index == 0 {
            cell
        } else {
            cell.border_l_1().border_color(theme::hairline())
        }
    });
    div()
        .flex()
        .border_t_1()
        .border_b_1()
        .border_color(theme::hairline())
        .children(cells)
        .into_any_element()
}

fn counts(value: &str) -> Option<(f32, f32)> {
    let mut words = value.split(' ');
    let added = words.next()?.strip_prefix('+')?.parse::<u16>().ok()?;
    let removed = words
        .next()
        .and_then(|word| word.strip_prefix('-'))
        .and_then(|word| word.parse::<u16>().ok())
        .unwrap_or(0);
    Some((f32::from(added), f32::from(removed)))
}

fn split_bar(added: f32, removed: f32, scale: f32, lit: bool) -> AnyElement {
    div()
        .flex()
        .w_full()
        .h(px(5.0))
        .rounded(px(3.0))
        .bg(theme::track())
        .child(
            div()
                .h_full()
                .w(relative(added / scale.max(1.0)))
                .bg(if lit { theme::accent() } else { theme::muted() }),
        )
        .child(
            div()
                .h_full()
                .w(relative(removed / scale.max(1.0)))
                .bg(theme::idle()),
        )
        .into_any_element()
}

fn path(label: &str) -> gpui::Div {
    let split = label.rfind('/').map_or(0, |at| at + 1);
    let (folder, name) = label.split_at(split);
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .gap(px(4.0))
        .child(mono(folder.to_string(), 11.5).text_color(theme::quiet()))
        .child(mono(name.to_string(), 11.5).min_w_0().truncate())
}

pub fn diff_map(rows: &[Fact]) -> Vec<AnyElement> {
    let scale = rows
        .iter()
        .filter_map(|fact| counts(&fact.value))
        .map(|(added, removed)| added + removed)
        .fold(1.0, f32::max);
    rows.iter()
        .enumerate()
        .map(|(index, fact)| {
            let (added, removed) = counts(&fact.value).unwrap_or_default();
            control(("figure-line", index), Role::Label, fact.spoken())
                .flex()
                .items_center()
                .gap(px(10.0))
                .h(px(20.0))
                .child(path(&fact.label))
                .child(div().w(px(56.0)).flex_none().child(split_bar(
                    added,
                    removed,
                    scale,
                    fact.tone == Tone::Accent,
                )))
                .child(
                    mono(fact.value.clone(), 11.0)
                        .w(px(52.0))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .text_color(theme::quiet()),
                )
                .into_any_element()
        })
        .collect()
}

fn divider() -> gpui::Div {
    let handle = div()
        .absolute()
        .left(px(-7.0))
        .top(px(34.0))
        .size(px(16.0))
        .rounded_full()
        .border_2()
        .border_color(theme::accent())
        .bg(theme::surface());
    div()
        .relative()
        .w(px(2.0))
        .h_full()
        .bg(theme::accent())
        .child(handle)
}

pub fn before_after() -> AnyElement {
    let half = |accent: bool| {
        let bar = move |width: f32| {
            div()
                .h(px(7.0))
                .w(relative(width))
                .rounded(px(3.0))
                .bg(if accent {
                    theme::hairline_strong()
                } else {
                    theme::hover()
                })
        };
        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(10.0))
            .child(bar(0.7))
            .child(bar(0.9))
            .child(bar(if accent { 0.5 } else { 0.8 }))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .h(px(84.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme::hairline())
                .bg(theme::surface())
                .child(half(false))
                .child(divider())
                .child(half(true)),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .child(
                    control("before", Role::Label, tr!("Before")).child(mono(tr!("Before"), 10.5)),
                )
                .child(control("after", Role::Label, tr!("After")).child(mono(tr!("After"), 10.5))),
        )
        .into_any_element()
}

fn falling(shell: &Shell, millis: u16, cx: &Context<Shell>) -> AnyElement {
    let sheet = div()
        .absolute()
        .left(relative(0.38))
        .w(relative(0.24))
        .h(px(46.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme::accent())
        .bg(theme::hover());
    if shell.motion == Motion::Live && !cx.reduce_motion() {
        sheet
            .with_animation(
                gpui::SharedString::from(format!("drop-{millis}")),
                Animation::new(Duration::from_millis(u64::from(millis))).repeat(),
                |sheet, progress| {
                    sheet
                        .top(px(10.0 + 70.0 * progress * progress))
                        .opacity(1.0 - progress * progress)
                },
            )
            .into_any_element()
    } else {
        sheet.top(px(34.0)).into_any_element()
    }
}

fn blocked_notices(shell: &Shell) -> Vec<AnyElement> {
    orbist_trace::skip!("Renders blocked capability notices for the sandboxed preview");
    shell
        .views
        .sandbox
        .notice()
        .into_iter()
        .enumerate()
        .map(|(index, notice)| {
            control(("blocked", index), Role::Label, notice.clone())
                .text_size(size_of(11.5))
                .text_color(theme::lava())
                .child(notice)
                .into_any_element()
        })
        .collect()
}

fn speed_scale(chosen: usize, controls: &[String]) -> AnyElement {
    orbist_trace::skip!("Renders the speed slider scale labels");
    let end = |index: usize, text: &String| {
        control(("speed-end", index), Role::Label, text.clone())
            .text_size(size_of(11.5))
            .text_color(theme::quiet())
            .child(text.clone())
    };
    let value = tr!("Speed {a0}", a0 = speed_name(chosen));
    div()
        .flex()
        .child(
            div()
                .flex_1()
                .children(controls.first().map(|text| end(0, text))),
        )
        .child(control("speed-value", Role::Label, value).child(mono(speed_name(chosen), 12.0)))
        .child(
            div()
                .flex_1()
                .flex()
                .justify_end()
                .children(controls.get(1).map(|text| end(1, text))),
        )
        .into_any_element()
}

pub fn preview(shell: &Shell, controls: &[String], cx: &mut Context<Shell>) -> Vec<AnyElement> {
    orbist_trace::skip!("Renders sandboxed card preview and blocked capability notices");
    let chosen = shell.views.speed;
    let millis = SPEEDS.get(chosen).map_or(1800, |speed| speed.0);
    let stage = div()
        .relative()
        .h(px(120.0))
        .overflow_hidden()
        .rounded(px(10.0))
        .bg(theme::void())
        .border_1()
        .border_color(theme::hairline())
        .child(
            div()
                .absolute()
                .top(px(42.0))
                .left(relative(0.39))
                .w(relative(0.24))
                .h(px(46.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme::hairline_strong()),
        )
        .child(falling(shell, millis, cx))
        .into_any_element();
    let stops = SPEEDS.iter().enumerate().map(|(index, speed)| {
        button(("speed", index), tr!("Speed stop {a0}", a0 = speed.1))
            .flex_1()
            .h(px(20.0))
            .child(
                div()
                    .size(px(if index == chosen { 18.0 } else { 9.0 }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(theme::accent())
                    .bg(match index.cmp(&chosen) {
                        std::cmp::Ordering::Less => theme::accent(),
                        std::cmp::Ordering::Equal => theme::raised(),
                        std::cmp::Ordering::Greater => theme::clear(),
                    })
                    .children(
                        (index == chosen)
                            .then(|| div().size(px(9.0)).rounded_full().bg(theme::accent())),
                    ),
            )
            .on_click(cx.listener(move |shell, _, _, cx| {
                if shell
                    .views
                    .sandbox
                    .request(crate::flows::Capability::CardAction, "set speed")
                {
                    shell.views.speed = index;
                }
                cx.notify();
            }))
    });
    let reached = f32::from(u8::try_from(chosen).unwrap_or(0)) * 0.2;
    let track = |width: f32, color: gpui::Hsla| {
        div()
            .absolute()
            .top(px(9.0))
            .left(relative(0.1))
            .w(relative(width))
            .h(px(2.0))
            .bg(color)
    };
    let stops = div()
        .relative()
        .flex()
        .child(track(0.8, theme::hairline_strong()))
        .child(track(reached, theme::accent()))
        .children(stops)
        .into_any_element();
    let mut elements = vec![stage, stops, speed_scale(chosen, controls)];
    elements.extend(blocked_notices(shell));
    elements
}
