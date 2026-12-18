use gpui::{
    AnyElement, AppContext, BoxShadow, Context, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
    point, prelude::FluentBuilder, px,
};
use gpui_component::StyledExt as _;

use super::super::Shell;
use super::super::common::{control, dot, heading, icon, mark, size_of};
use super::{Head, act, card, label, outline, row, section, titled};
use crate::cues::Cue;
use crate::pages::Intent;
use crate::sources::{PanelEntry, Visibility};
use crate::theme;

const RAILS: [(&str, bool); 2] = [("Left rail", false), ("Right rail", true)];
const ZONES: [(&str, bool); 2] = [("Top", false), ("Bottom", true)];

struct Dragged(String);

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(12.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme::accent())
            .bg(theme::raised())
            .text_size(size_of(12.5))
            .text_color(theme::text())
            .child(self.0.clone())
    }
}

fn glyph(name: &str) -> &'static str {
    orbist_trace::skip!("Static panel icon mapping");
    match name {
        "Batches" => "batch",
        "Automation" => "automation",
        "Activity" => "activity",
        "Tasks" => "board",
        "Knowledge" => "knowledge",
        "Crew" => "crew",
        _ => "doc",
    }
}

fn next_place(panel: &PanelEntry) -> Intent {
    let (right, bottom) = if panel.bottom {
        (!panel.right, false)
    } else {
        (panel.right, true)
    };
    Intent::MovePanel(panel.name.clone(), right, bottom)
}

fn zone_box() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(12.0))
        .border_1()
        .border_dashed()
        .border_color(theme::hairline())
}

fn miniature(entries: &[PanelEntry]) -> AnyElement {
    let rail = |right: bool| {
        div()
            .w(px(200.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .children(ZONES.map(|(_, bottom)| {
                zone_box()
                    .h(px(84.0))
                    .p(px(8.0))
                    .gap(px(6.0))
                    .overflow_hidden()
                    .when(bottom, Styled::justify_end)
                    .children(
                        entries
                            .iter()
                            .filter(|panel| panel.right == right && panel.bottom == bottom)
                            .filter(|panel| panel.visibility != Visibility::Hidden)
                            .map(|panel| {
                                div()
                                    .flex_none()
                                    .h(px(if panel.visibility == Visibility::Shown {
                                        30.0
                                    } else {
                                        18.0
                                    }))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(theme::hairline_strong())
                                    .bg(theme::raised())
                            }),
                    )
            }))
    };
    let count = |right: bool| {
        entries
            .iter()
            .filter(|panel| panel.right == right && panel.visibility != Visibility::Hidden)
            .count()
    };
    let spoken = SharedString::from(tr!(
        "Window preview: {a0} panels left, {a1} panels right",
        a0 = count(false),
        a1 = count(true)
    ));
    let stage = zone_box().flex_1().justify_center().px(px(10.0)).child(
        div()
            .h(px(64.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme::hairline_strong())
            .bg(theme::accent_fill())
            .shadow(vec![BoxShadow {
                color: theme::accent().opacity(0.2),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(18.0),
                spread_radius: px(0.0),
                inset: false,
            }]),
    );
    card()
        .p(px(22.0))
        .child(
            control("window-preview", Role::Image, spoken)
                .flex()
                .gap(px(16.0))
                .h(px(180.0))
                .child(rail(false))
                .child(stage)
                .child(rail(true)),
        )
        .into_any_element()
}

fn grip() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .children((0..3).map(|_| {
            div()
                .flex()
                .gap(px(3.0))
                .children((0..2).map(|_| dot(theme::quiet(), 2.5)))
        }))
}

fn display_name(panel: &PanelEntry) -> &str {
    orbist_trace::skip!("Translate built-in panel names without changing stored identifiers");
    match panel.name.as_str() {
        "Batches" => tr!("Batches"),
        "Automation" => tr!("Automation"),
        name => name,
    }
}

fn pill(panel: &PanelEntry, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Read-only rendering of one panel choice");
    let state = panel.visibility;
    let (text, edge, cue, tint) = match state {
        Visibility::Shown => (theme::text(), theme::accent(), Cue::Solid, theme::accent()),
        Visibility::Collapsed => (
            theme::muted(),
            theme::hairline_strong(),
            Cue::Solid,
            theme::quiet(),
        ),
        Visibility::Hidden => (
            theme::quiet(),
            theme::hairline_strong(),
            Cue::Ring,
            theme::quiet(),
        ),
    };
    act(
        format!("{}: {}", display_name(panel), state.name()),
        Intent::CyclePanel(panel.name.clone()),
        cx,
    )
    .flex_none()
    .h(px(24.0))
    .px(px(10.0))
    .gap(px(6.0))
    .rounded_full()
    .border_1()
    .border_color(edge)
    .text_size(size_of(11.5))
    .text_color(text)
    .child(mark(cue, tint, 6.0))
    .child(state.name())
    .into_any_element()
}

fn panel_row(panel: &PanelEntry, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Render panel controls using stable stored identifiers");
    let name = display_name(panel).to_owned();
    let side = if panel.right {
        tr!("right rail")
    } else {
        tr!("left rail")
    };
    let note = panel.empty_note.clone().unwrap_or_default();
    let only = panel.only.clone().map(|only| {
        div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(size_of(11.0))
            .text_color(theme::muted())
            .child(icon("folder", 11.0, theme::quiet()))
            .child(only)
    });
    let handle = act(tr!("{name}: Move", name = name), next_place(panel), cx)
        .flex_none()
        .size(px(16.0))
        .cursor_grab()
        .child(grip())
        .on_drag(panel.name.clone(), |name, _, _, cx| {
            cx.new(|_| Dragged(name.clone()))
        });
    row(format!("{name}: {side}, {}", panel.visibility.name()))
        .flex_nowrap()
        .gap(px(10.0))
        .px(px(12.0))
        .child(handle)
        .child(icon(glyph(&panel.name), 15.0, theme::muted()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(size_of(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(name.clone()),
                )
                .children((!note.is_empty()).then(|| {
                    div()
                        .text_size(size_of(11.0))
                        .whitespace_nowrap()
                        .text_color(theme::quiet())
                        .child(note)
                }))
                .children(only),
        )
        .child(pill(panel, cx))
        .child(
            act(
                tr!("{name}: Remove", name = name),
                Intent::RemovePanel(panel.name.clone()),
                cx,
            )
            .flex_none()
            .size(px(22.0))
            .child(icon("x", 11.0, theme::quiet())),
        )
        .into_any_element()
}

fn drop_zone(
    title: &str,
    right: bool,
    bottom: bool,
    entries: &[PanelEntry],
    cx: &mut Context<Shell>,
) -> AnyElement {
    let rows: Vec<_> = entries
        .iter()
        .filter(|panel| panel.right == right && panel.bottom == bottom)
        .enumerate()
        .map(|(index, panel)| {
            div()
                .when(index > 0, |row| {
                    row.border_t_1().border_color(theme::hairline_faint())
                })
                .child(panel_row(panel, cx))
        })
        .collect();
    let empty = rows.is_empty().then(|| {
        div()
            .px(px(14.0))
            .pt(px(8.0))
            .text_size(size_of(12.0))
            .text_color(theme::quiet())
            .child(tr!("Drag a panel here"))
    });
    let spoken = format!("{} {title}", if right { tr!("Right") } else { tr!("Left") });
    label(spoken)
        .flex()
        .flex_col()
        .min_h(px(84.0))
        .rounded(px(16.0))
        .border_1()
        .border_dashed()
        .border_color(theme::hairline_strong())
        .bg(theme::surface())
        .child(div().px(px(14.0)).pt(px(10.0)).child(heading(title)))
        .children(rows)
        .children(empty)
        .drag_over::<String>(|style, _, _, _| style.border_color(theme::accent()))
        .on_drop(cx.listener(move |shell, name: &String, window, cx| {
            let moved = Intent::MovePanel(name.clone(), right, bottom);
            shell.run_setting(&moved, window, cx);
        }))
        .into_any_element()
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    let entries = shell.sources().panel_entries();
    let rails: Vec<_> = RAILS
        .into_iter()
        .map(|(title, right)| {
            let title = crate::locale::shown(title);
            let zones: Vec<_> = ZONES
                .into_iter()
                .map(|(zone, bottom)| {
                    drop_zone(crate::locale::shown(zone), right, bottom, &entries, cx)
                })
                .collect();
            div()
                .flex_1()
                .min_w_0()
                .child(section(title, div().v_flex().gap(px(12.0)).children(zones)))
        })
        .collect();
    let reset = card().child(
        row(tr!("Reset to defaults"))
            .child(icon("reset", 16.0, theme::lava()))
            .child(
                titled(
                    tr!("Reset to defaults"),
                    tr!("Every panel goes back to where it started"),
                )
                .text_color(theme::lava()),
            )
            .child(
                outline(
                    tr!("Reset to defaults: Reset"),
                    tr!("Reset"),
                    Intent::ResetPanels,
                    cx,
                )
                .border_color(theme::danger_edge())
                .text_color(theme::lava()),
            ),
    );
    (
        Head::new(
            tr!("Panels"),
            tr!("Drag a panel to move it. Click its state to show, collapse or hide it."),
        ),
        vec![
            miniature(&entries),
            div()
                .flex()
                .items_start()
                .gap(px(28.0))
                .children(rails)
                .into_any_element(),
            section(tr!("Start over"), reset),
        ],
    )
}
