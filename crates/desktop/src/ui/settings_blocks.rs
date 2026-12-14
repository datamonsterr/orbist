use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::input::Input;

use super::Shell;
use super::common::{button, control, dot, heading, icon, mono, size_of};
use super::settings_figures::{self, meter, steps};
use super::stage::crew_pod;
use crate::model::CrewState;
use crate::pages::{Block, Control, Intent, Page, Row};
use crate::theme;

fn pressed(
    id: SharedString,
    label: String,
    intent: Intent,
    cx: &mut Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    button(id, label).on_click(cx.listener(move |shell, _, window, cx| {
        shell.run_setting(&intent, window, cx);
    }))
}

fn switch(
    id: SharedString,
    label: &str,
    on: bool,
    intent: Intent,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let state = if on { "on" } else { "off" };
    let knob =
        div()
            .size(px(14.0))
            .rounded_full()
            .bg(if on { theme::accent() } else { theme::quiet() });
    pressed(id, format!("{label}, {state}"), intent, cx)
        .role(Role::Switch)
        .flex_none()
        .w(px(34.0))
        .h(px(20.0))
        .rounded_full()
        .border_1()
        .border_color(if on {
            theme::accent()
        } else {
            theme::hairline_strong()
        })
        .bg(if on {
            theme::accent_fill()
        } else {
            theme::hover()
        })
        .px(px(2.0))
        .justify_start()
        .children(on.then(|| div().flex_1()))
        .child(knob)
        .into_any_element()
}

fn control_of(id: &str, row: &Row, index: usize, cx: &mut Context<Shell>) -> AnyElement {
    let id = |name: &str| SharedString::from(format!("{id}-{index}-{name}"));
    match &row.controls[index] {
        Control::Switch(on, intent) => switch(id("switch"), &row.label, *on, intent.clone(), cx),
        Control::Button(name, intent) => pressed(
            id(name),
            format!("{}: {name}", row.label),
            intent.clone(),
            cx,
        )
        .flex_none()
        .h(px(30.0))
        .px(px(12.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .text_size(size_of(12.5))
        .child(name.clone())
        .into_any_element(),
        Control::Choice(options, picked) => div()
            .flex()
            .flex_wrap()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme::hairline())
            .children(
                options
                    .iter()
                    .enumerate()
                    .map(|(position, (name, intent))| {
                        let current = position == *picked;
                        pressed(
                            id(name),
                            format!("{}: {name}", row.label),
                            intent.clone(),
                            cx,
                        )
                        .aria_selected(current)
                        .h(px(26.0))
                        .px(px(10.0))
                        .text_size(size_of(12.0))
                        .bg(if current {
                            theme::hover()
                        } else {
                            theme::clear()
                        })
                        .text_color(if current {
                            theme::text()
                        } else {
                            theme::quiet()
                        })
                        .child(name.clone())
                    }),
            )
            .into_any_element(),
    }
}

fn lead(row: &Row) -> AnyElement {
    let color = if row.alert {
        theme::ember()
    } else {
        theme::quiet()
    };
    match row.pod {
        Some(provider) => crew_pod(provider, CrewState::Queued, 30.0),
        None => icon(row.icon, 16.0, color),
    }
}

fn row(id: &str, row: &Row, tile: bool, cx: &mut Context<Shell>) -> gpui::Stateful<gpui::Div> {
    let text = div()
        .map(|text| {
            if tile {
                text.w_full()
            } else {
                text.flex_1().min_w(px(150.0))
            }
        })
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_between()
                .gap(px(8.0))
                .child(div().text_size(size_of(14.0)).child(row.label.clone()))
                .child(
                    mono(row.value.clone(), 12.0)
                        .min_w_0()
                        .text_color(theme::muted()),
                ),
        )
        .children((!row.hint.is_empty()).then(|| {
            div()
                .text_size(size_of(12.5))
                .text_color(theme::quiet())
                .child(row.hint.clone())
        }))
        .children(row.share.map(|share| {
            if row.stepped {
                steps(share).into_any_element()
            } else {
                meter(share, row.tick, row.alert).into_any_element()
            }
        }));
    let mut line = match &row.open {
        Some(intent) => pressed(
            SharedString::from(format!("{id}-row")),
            row.spoken(),
            intent.clone(),
            cx,
        )
        .justify_start()
        .text_left(),
        None => control(
            SharedString::from(format!("{id}-row")),
            Role::Group,
            row.spoken(),
        ),
    };
    line = line
        .flex()
        .map(|line| {
            if tile {
                line.flex_col().items_start()
            } else {
                line.flex_wrap().items_center()
            }
        })
        .gap(px(12.0))
        .min_h(px(52.0))
        .px(px(16.0))
        .py(px(10.0))
        .child(lead(row))
        .child(text)
        .children(row.health.map(|healthy| {
            dot(
                if healthy {
                    theme::accent()
                } else {
                    theme::idle()
                },
                7.0,
            )
        }));
    for index in 0..row.controls.len() {
        line = line.child(control_of(id, row, index, cx));
    }
    line
}

fn inputs(shell: &Shell) -> AnyElement {
    let field = |label: &'static str, state| {
        control(label, Role::Group, label)
            .flex_1()
            .min_w(px(180.0))
            .child(Input::new(state))
    };
    div()
        .flex()
        .flex_wrap()
        .gap(px(10.0))
        .px(px(16.0))
        .py(px(10.0))
        .child(field("Folder to add", &shell.new_folder))
        .child(field("Goal of the project", &shell.new_goal))
        .into_any_element()
}

fn block(shell: &Shell, position: usize, block: &Block, cx: &mut Context<Shell>) -> AnyElement {
    let adds = block.rows.iter().any(|row| {
        row.controls
            .iter()
            .any(|control| matches!(control, Control::Button(_, Intent::AddProject)))
    });
    let rows: Vec<_> = block
        .rows
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let line = row(&format!("{position}-{index}"), item, block.tiles, cx);
            if block.tiles {
                line.w(px(244.0))
                    .flex_grow(1.0)
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(theme::hairline())
                    .bg(theme::surface())
                    .when(item.dashed, Styled::border_dashed)
            } else if index > 0 {
                line.border_t_1().border_color(theme::hairline_faint())
            } else {
                line
            }
        })
        .collect();
    let figure = block
        .figure
        .as_ref()
        .map(|figure| settings_figures::figure(figure, cx));
    let body = if block.tiles {
        div().flex().flex_wrap().gap(px(8.0)).children(rows)
    } else {
        div()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface())
            .children(adds.then(|| inputs(shell)))
            .children(rows)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(div().pl(px(4.0)).child(heading(&block.heading)))
        .children(figure)
        .children((!block.rows.is_empty()).then_some(body))
        .into_any_element()
}

pub fn blocks(shell: &Shell, page: &Page, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let mut drawn: Vec<_> = page
        .blocks
        .iter()
        .enumerate()
        .map(|(position, item)| block(shell, position, item, cx))
        .collect();
    if !page.split {
        return drawn;
    }
    let detail = drawn.split_off(1);
    vec![
        div()
            .flex()
            .items_start()
            .gap(px(16.0))
            .child(div().w(px(240.0)).flex_none().children(drawn))
            .child(div().flex_1().min_w_0().children(detail))
            .into_any_element(),
    ]
}
