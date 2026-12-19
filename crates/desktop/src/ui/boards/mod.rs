mod appearance;
mod automation;
pub(super) mod cloud;
mod devices;
mod fleet;
mod import;
mod integrations;
mod intelligence;
#[cfg(any(debug_assertions, feature = "alpha"))]
mod observe;
mod panels;
pub(super) mod projects;
mod runbooks;
mod secrets;
mod usage;

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};

use super::Shell;
use super::common::{button, control, heading, icon, size_of};
use crate::pages::{Intent, PageState, SettingsTab};
use crate::theme;
use gpui::Entity;
use gpui_component::input::{Input, InputState};

pub struct Head {
    pub title: String,
    pub beside: Vec<AnyElement>,
    pub lede: String,
    pub actions: Vec<AnyElement>,
}

impl Head {
    pub fn new(title: impl Into<String>, lede: &str) -> Self {
        orbist_trace::skip!("Builds an empty page header");
        Self {
            title: title.into(),
            beside: Vec::new(),
            lede: lede.to_owned(),
            actions: Vec::new(),
        }
    }
}

pub fn view(
    shell: &Shell,
    state: &PageState,
    window: &mut gpui::Window,
    cx: &mut Context<Shell>,
) -> Option<(Head, Vec<AnyElement>)> {
    orbist_trace::skip!("view only builds view elements from current state and changes nothing");
    let (head, mut body) = match state.tab {
        SettingsTab::Appearance => Some(appearance::view(shell, cx)),
        SettingsTab::Intelligence
        | SettingsTab::Models
        | SettingsTab::Routing
        | SettingsTab::Limits => Some(intelligence::view(shell, state, window, cx)),
        SettingsTab::Usage => Some(usage::view(shell, state, cx)),
        SettingsTab::Runbooks => Some(runbooks::view(shell, cx)),
        SettingsTab::Automation => Some(automation::list(shell, state, cx)),
        SettingsTab::AutomationRule(index) => automation::rule(shell, index, state, cx),
        SettingsTab::Integrations => Some(integrations::view(shell, state, cx)),
        SettingsTab::Secrets => Some(secrets::view(shell, cx)),
        SettingsTab::PersonalCloud => Some(cloud::page(shell, cx)),
        SettingsTab::DeviceHealth(index) | SettingsTab::MachineSetup(index) => {
            Some(cloud::health(shell, index, cx))
        }
        SettingsTab::Devices => Some(devices::view(shell, state, window, cx)),
        SettingsTab::Projects => Some(projects::list(shell, state, cx)),
        SettingsTab::ProjectPage(index) => projects::page(shell, index, state, cx),
        SettingsTab::Panels => Some(panels::view(shell, cx)),
        #[cfg(any(debug_assertions, feature = "alpha"))]
        SettingsTab::Observe => observe::view(shell, state, cx),
        _ => None,
    }?;
    if let Some(error) = &state.settings_error {
        let error = rust_i18n::t!(error.as_str()).into_owned();
        body.insert(
            0,
            row(error.clone())
                .text_color(theme::lava())
                .child(error)
                .into_any_element(),
        );
    }
    Some((head, body))
}

pub fn phone_dialog(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    orbist_trace::skip!("Delegates to the traced Add a phone dialog renderer");
    devices::phone_dialog(shell, cx)
}

pub fn act(
    label: impl Into<SharedString>,
    intent: Intent,
    cx: &mut Context<Shell>,
) -> Stateful<Div> {
    orbist_trace::skip!("act only builds view elements from current state and changes nothing");
    let label: SharedString = label.into();
    if matches!(intent, Intent::NeedsAccount) {
        return control(
            label.clone(),
            Role::Button,
            format!("{label} · {}", tr!("No accounts")),
        )
        .flex()
        .items_center()
        .justify_center()
        .opacity(0.45);
    }
    let keyboard = matches!(
        &intent,
        Intent::NextLanguage
            | Intent::PreviewImportHome
            | Intent::ImportHome
            | Intent::ClearImportPreview
            | Intent::ImportLocal(_)
            | Intent::EditMcp(..)
            | Intent::SaveMcp
            | Intent::RunMcp(..)
            | Intent::ConfirmMcp
            | Intent::Policy(..)
            | Intent::CheckIntegration(..)
            | Intent::ShowCommand(..)
            | Intent::ShowActions(..)
            | Intent::SignIn(_)
            | Intent::RevokeAlways(_)
            | Intent::EditAccount(..)
            | Intent::Account(..)
            | Intent::SaveAccount
            | Intent::CancelAccount
            | Intent::CustomEndpoint(_)
            | Intent::ConnectEndpoint
            | Intent::ReadCode(..)
            | Intent::Limit(..)
            | Intent::EditLimit(..)
            | Intent::Preset(..)
            | Intent::RenameDevice(..)
            | Intent::AddressDevice(..)
            | Intent::Device(..)
            | Intent::OpenSignInUrl(_)
            | Intent::CopySignIn(_)
            | Intent::System1(_)
            | Intent::General(_)
            | Intent::PromptPurge
            | Intent::PromptReset
            | Intent::PromptRemoval(_)
            | Intent::ConfirmPurge
            | Intent::ConfirmReset
            | Intent::ConfirmRemoval(_)
            | Intent::CancelDestructive
            | Intent::Update(_)
            | Intent::Fleet(_)
            | Intent::SavingsSource(_)
            | Intent::Cloud(_)
            | Intent::ReviewConfiguration(..)
            | Intent::Configuration(..)
            | Intent::InvitePhone
            | Intent::RevokeInvites
            | Intent::CopyInvite(_)
            | Intent::Open(
                SettingsTab::General
                    | SettingsTab::Projects
                    | SettingsTab::Automation
                    | SettingsTab::Intelligence
                    | SettingsTab::PersonalCloud
                    | SettingsTab::Devices
                    | SettingsTab::DeviceHealth(_)
                    | SettingsTab::MachineSetup(_)
            )
    ) || matches!(&intent, Intent::Menu(name) if name == tr!("Decision & extraction chain") || name == crate::pages::PHONE_DIALOG);
    let id = if matches!(intent, Intent::NextLanguage) {
        SharedString::from("language-change")
    } else {
        label.clone()
    };
    button(id, label)
        .when(keyboard, |button| {
            let action = intent.clone();
            button
                .on_action(cx.listener(move |shell, _: &super::Open, window, cx| {
                    shell.run_setting(&action, window, cx);
                    cx.stop_propagation();
                }))
                .focusable()
                .tab_stop(true)
                .focus(|style| style.border_2().border_color(theme::accent()))
        })
        .on_click(cx.listener(move |shell, _, window, cx| {
            shell.run_setting(&intent, window, cx);
        }))
}

pub fn outline(
    label: impl Into<SharedString>,
    text: impl Into<SharedString>,
    intent: Intent,
    cx: &mut Context<Shell>,
) -> Stateful<Div> {
    act(label, intent, cx)
        .flex_none()
        .h(px(30.0))
        .px(px(12.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .text_size(size_of(12.5))
        .child(text.into())
}

pub fn link(
    label: impl Into<SharedString>,
    text: impl Into<SharedString>,
    intent: Intent,
    cx: &mut Context<Shell>,
) -> Stateful<Div> {
    act(label, intent, cx)
        .flex_none()
        .h(px(28.0))
        .px(px(6.0))
        .gap(px(4.0))
        .text_size(size_of(13.0))
        .text_color(theme::muted())
        .child(text.into())
        .child(icon("chevron", 12.0, theme::quiet()))
}

pub fn switch(label: &str, on: bool, intent: Intent, cx: &mut Context<Shell>) -> AnyElement {
    let state = if on { tr!("on") } else { tr!("off") };
    let knob =
        div()
            .size(px(14.0))
            .rounded_full()
            .bg(if on { theme::accent() } else { theme::quiet() });
    act(format!("{label}, {state}"), intent, cx)
        .role(Role::Switch)
        .flex_none()
        .w(px(34.0))
        .h(px(20.0))
        .rounded_full()
        .border_1()
        .border_color(if on { theme::accent() } else { theme::edge() })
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

pub fn segmented(
    prefix: &str,
    options: Vec<(String, Intent)>,
    picked: usize,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let parts: Vec<_> = options
        .into_iter()
        .enumerate()
        .map(|(index, (name, intent))| {
            let current = index == picked;
            act(format!("{prefix}: {name}"), intent, cx)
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
                .child(name)
        })
        .collect();
    div()
        .flex()
        .flex_none()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme::hairline())
        .children(parts)
        .into_any_element()
}

pub fn field(label: &'static str, state: &Entity<InputState>) -> Stateful<Div> {
    control(label, Role::Group, label).child(Input::new(state))
}

pub fn label(spoken: impl Into<SharedString>) -> Stateful<Div> {
    let spoken: SharedString = spoken.into();
    control(spoken.clone(), Role::Label, spoken)
}

pub fn quiet(text: impl Into<SharedString>) -> Div {
    orbist_trace::skip!("Builds a quiet text line");
    let text: SharedString = text.into();
    div()
        .min_w_0()
        .when_some(super::probe::text(&text), |line, name| {
            line.debug_selector(move || name)
        })
        .text_size(size_of(12.5))
        .text_color(theme::quiet())
        .child(text)
}

pub fn card() -> Div {
    orbist_trace::skip!("Builds a plain card container");
    div()
        .when_some(super::probe::card(), |card, name| {
            card.debug_selector(move || name)
        })
        .flex()
        .flex_col()
        .rounded(px(12.0))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::surface())
}

pub fn divided(rows: impl IntoIterator<Item = AnyElement>) -> Div {
    orbist_trace::skip!("Builds a divided card from rows");
    let rows: Vec<AnyElement> = rows.into_iter().collect();
    if rows.is_empty() {
        return card().child(row(tr!("Nothing here yet")).child(quiet(tr!("Nothing here yet"))));
    }
    card().children(rows.into_iter().enumerate().map(|(index, row)| {
        div()
            .when(index > 0, |line| {
                line.border_t_1().border_color(theme::hairline_faint())
            })
            .child(row)
    }))
}

pub fn section(name: &str, body: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            control(
                SharedString::from(format!("section-{name}")),
                Role::Heading,
                name.to_owned(),
            )
            .pl(px(4.0))
            .child(heading(name)),
        )
        .child(body)
        .into_any_element()
}

pub fn row(spoken: impl Into<SharedString>) -> Stateful<Div> {
    let spoken: SharedString = spoken.into();
    control(spoken.clone(), Role::Group, spoken)
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(12.0))
        .min_h(px(52.0))
        .px(px(16.0))
        .py(px(10.0))
}

pub fn titled(title: impl Into<SharedString>, sub: impl Into<SharedString>) -> Div {
    orbist_trace::skip!("Builds a title and hint block");
    let sub: SharedString = sub.into();
    let title: SharedString = title.into();
    div()
        .flex_1()
        .min_w(px(150.0))
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .min_w_0()
                .when_some(super::probe::text(&title), |line, name| {
                    line.debug_selector(move || name)
                })
                .text_size(size_of(14.0))
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .children((!sub.is_empty()).then(|| quiet(sub)))
}

pub fn tile(glyph: &str, color: gpui::Hsla) -> AnyElement {
    div()
        .flex_none()
        .size(px(30.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .bg(theme::raised())
        .child(icon(glyph, 15.0, color))
        .into_any_element()
}

pub fn popup(items: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    floating(false, items)
}

pub fn floating(above: bool, items: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    gpui::deferred(
        card()
            .absolute()
            .map(|card| {
                if above {
                    card.bottom_full().mb(px(4.0))
                } else {
                    card.top_full().mt(px(4.0))
                }
            })
            .right_0()
            .min_w(px(220.0))
            .p(px(4.0))
            .bg(theme::raised())
            .border_color(theme::hairline_strong())
            .occlude()
            .children(items),
    )
    .into_any_element()
}

pub fn item(
    label: impl Into<SharedString>,
    glyph: &str,
    text: impl Into<SharedString>,
    intent: Intent,
    cx: &mut Context<Shell>,
) -> Stateful<Div> {
    act(label, intent, cx)
        .justify_start()
        .h(px(30.0))
        .px(px(10.0))
        .gap(px(10.0))
        .text_size(size_of(13.0))
        .child(icon(glyph, 14.0, theme::muted()))
        .child(div().flex_1().child(text.into()))
}

pub fn dropdown(
    name: &str,
    current: &str,
    options: Vec<(String, Intent)>,
    state: &PageState,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let open = state.menu.as_deref() == Some(name);
    let list = open.then(|| {
        popup(options.into_iter().map(|(option, intent)| {
            let glyph = if option == current { "check" } else { "dots" };
            item(
                tr!("{name} option: {option}", name = name, option = option),
                glyph,
                option,
                intent,
                cx,
            )
            .into_any_element()
        }))
    });
    div()
        .relative()
        .flex_none()
        .child(
            act(
                format!("{name}: {current}"),
                Intent::Menu(name.to_owned()),
                cx,
            )
            .h(px(30.0))
            .px(px(12.0))
            .gap(px(8.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme::hairline_strong())
            .font_family(theme::mono())
            .text_size(size_of(12.5))
            .child(current.to_owned())
            .child(icon("down", 12.0, theme::quiet())),
        )
        .children(list)
        .into_any_element()
}
