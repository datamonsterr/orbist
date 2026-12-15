use gpui::{
    AnyElement, Div, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, div, px, svg,
};

use crate::cues::Cue;
use crate::theme;

pub fn size_of(points: f32) -> gpui::Rems {
    gpui::rems(points / 16.0)
}

pub fn control(
    id: impl Into<ElementId>,
    role: Role,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    let selector = label.to_string();
    div()
        .id(id)
        .role(role)
        .aria_label(label)
        .debug_selector(move || selector)
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    control(id, Role::Button, label)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(|style| style.bg(theme::hover()))
}

pub fn icon(name: &str, size: f32, color: gpui::Hsla) -> AnyElement {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(size))
        .flex_none()
        .text_color(color)
        .into_any_element()
}

pub fn keycap(text: impl Into<SharedString>) -> AnyElement {
    div()
        .flex_none()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .font_family(theme::mono())
        .font_weight(FontWeight::MEDIUM)
        .text_size(size_of(10.5))
        .line_height(size_of(13.0))
        .text_color(theme::muted())
        .child(text.into())
        .into_any_element()
}

pub fn heading(text: &str) -> AnyElement {
    heading_in(text, theme::quiet())
}

pub fn heading_in(text: &str, color: gpui::Hsla) -> AnyElement {
    div()
        .text_size(size_of(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(SharedString::from(text.to_uppercase()))
        .into_any_element()
}

pub fn dot(color: gpui::Hsla, size: f32) -> AnyElement {
    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(color)
        .into_any_element()
}

pub fn mark(cue: Cue, color: gpui::Hsla, size: f32) -> AnyElement {
    let ring = || {
        div()
            .flex_none()
            .size(px(size))
            .rounded_full()
            .border_1()
            .border_color(color)
    };
    match cue {
        Cue::Solid => dot(color, size),
        Cue::Ring => ring().into_any_element(),
        Cue::Dashed => ring().border_dashed().into_any_element(),
        Cue::Check => icon("check", size + 4.0, color).into_any_element(),
        Cue::Cross => icon("x", size + 4.0, color).into_any_element(),
        Cue::Alert => icon("alert", size + 4.0, color).into_any_element(),
        Cue::Pause => icon("pause", size + 4.0, color).into_any_element(),
    }
}

pub fn mono(text: impl Into<SharedString>, size: f32) -> Div {
    div()
        .font_family(theme::mono())
        .text_size(size_of(size))
        .child(text.into())
}
