use gpui::{
    AnyElement, Div, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, div, px, svg,
};

use gpui::prelude::FluentBuilder;

use crate::cloud::sign_in_enabled;
use crate::cues::Cue;
use crate::theme;
use orbist_protocol::cloud::{CloudView, SignInChoice};

pub fn size_of(points: f32) -> gpui::Rems {
    gpui::rems(points / 16.0)
}

pub fn control(
    id: impl Into<ElementId>,
    role: Role,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    orbist_trace::skip!("Builds a labelled control element");
    let label: SharedString = label.into();
    let selector = label.to_string();
    super::probe::note(&selector);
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

pub(super) fn sign_in_note(view: &CloudView) -> Option<&'static str> {
    orbist_trace::skip!("Static explanation of missing sign-in apps");
    match (
        sign_in_enabled(view, &SignInChoice::GitHub),
        sign_in_enabled(view, &SignInChoice::Google),
    ) {
        (true, true) => None,
        (false, false) => Some(tr!("This build has no GitHub or Google sign-in app.")),
        (false, true) => Some(tr!("This build has no GitHub sign-in app.")),
        (true, false) => Some(tr!("This build has no Google sign-in app.")),
    }
}

pub(super) fn disabled_sign_in(name: &'static str) -> Stateful<Div> {
    orbist_trace::skip!("Static disabled sign-in label has no action");
    let label = format!("{name} · {}", tr!("Disabled"));
    control(name, Role::Label, label.clone())
        .flex()
        .items_center()
        .text_color(theme::quiet())
        .child(label)
}

pub(super) fn setup_steps(
    anchor: &'static str,
    topic: &'static str,
    cx: &mut gpui::Context<super::Shell>,
) -> AnyElement {
    orbist_trace::skip!("Static link to public setup instructions");
    let label = tr!("Setup steps");
    button(anchor, label)
        .aria_description(topic)
        .text_size(size_of(13.0))
        .text_color(theme::accent())
        .child(label)
        .on_click(cx.listener(move |_, _, _, cx| {
            super::open_url(
                format!(
                    "https://github.com/orbister/orbist/blob/main/docs/development.md#{anchor}"
                ),
                cx,
            );
        }))
        .into_any_element()
}

pub(super) fn project_mark([color, glyph]: [u8; 2]) -> (&'static str, gpui::Hsla) {
    orbist_trace::skip!("Pure project palette lookup shared by tab and canvas");
    let colors = if crate::theme::is_light() {
        [
            0x00_65_77, 0x71_41_aa, 0x00_68_44, 0x93_42_76, 0x80_53_00, 0x22_59_a1,
        ]
    } else {
        [
            0x79_e5_fa, 0xc5_ab_ff, 0x77_e4_b0, 0xff_a9_db, 0xff_d4_79, 0x92_c5_ff,
        ]
    };
    (
        ["folder", "bolt", "branch", "book", "code", "cpu"][usize::from(glyph % 6)],
        gpui::rgb(colors[usize::from(color % 6)]).into(),
    )
}

pub fn icon(name: &str, size: f32, color: gpui::Hsla) -> AnyElement {
    orbist_trace::skip!("Builds an icon element and notes a missing asset for tests");
    super::probe::icon(name);
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(size))
        .flex_none()
        .text_color(color)
        .into_any_element()
}

pub fn glyph(name: &str, size: f32, color: gpui::Hsla) -> AnyElement {
    orbist_trace::skip!("Builds a row icon element");
    div()
        .flex_none()
        .when_some(super::probe::glyph(name), |wrap, selector| {
            wrap.debug_selector(move || selector)
        })
        .child(icon(name, size, color))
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
    orbist_trace::skip!("Builds a monospace text element");
    let text: SharedString = text.into();
    let selector = super::probe::text(&text);
    div()
        .min_w_0()
        .font_family(theme::mono())
        .text_size(size_of(size))
        .when_some(selector, |line, selector| {
            line.debug_selector(move || selector)
        })
        .child(text)
}
