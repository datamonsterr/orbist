use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Role, StatefulInteractiveElement, Styled, canvas, div, prelude::FluentBuilder as _, px, svg,
};

use gpui_component::TitleBar;
use gpui_component::input::Input;

use super::common::{button, control, dot, heading, icon, keycap, mono, size_of};
use super::draw::{orbit, tesseract};
use super::stage::glow;
use super::{Shell, chrome};
use crate::cloud::sign_in_enabled;
use crate::keys::{Command, keycap_for, labelled, primary_keystroke};
use crate::model::Provider;
use crate::theme;
use orbist_protocol::cloud::{CloudView, SignInChoice};

const CHOICES: [(&str, &str, &str); 3] = [
    (
        "choice-laptop",
        "This computer",
        "Sign in to a subscription here. I live and work on this computer.",
    ),
    (
        "choice-remote",
        "Another computer",
        "Let me run on another computer. You control me from here.",
    ),
    (
        "choice-pulse",
        "One already running",
        "Connect to me where I already run on another computer, and control me from here.",
    ),
];

fn choices(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let cards = CHOICES
        .into_iter()
        .enumerate()
        .map(|(index, (glyph, title, text))| {
            let title = crate::locale::shown(title);
            let text = crate::locale::shown(text);
            let chosen = shell.session.first_run_choice() == index;
            let color = if chosen {
                theme::accent()
            } else {
                theme::quiet()
            };
            button(("choice", index), labelled(title, &Command::Open.keycap()))
                .role(Role::RadioButton)
                .aria_selected(chosen)
                .flex_col()
                .w(px(240.0))
                .h(px(244.0))
                .p(px(20.0))
                .gap(px(18.0))
                .rounded(px(16.0))
                .bg(theme::raised())
                .when(chosen, |card| {
                    card.shadow(glow(theme::accent().opacity(0.25), 24.0))
                })
                .border_1()
                .border_color(if chosen {
                    theme::accent().opacity(0.7)
                } else {
                    theme::hairline()
                })
                .child(icon(glyph, 56.0, color))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(size_of(16.0))
                                .font_weight(FontWeight::MEDIUM)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(size_of(12.5))
                                .text_center()
                                .text_color(theme::muted())
                                .child(text),
                        ),
                )
                .child(
                    div()
                        .h(px(17.0))
                        .children(chosen.then(|| keycap(Command::Open.keycap()))),
                )
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.session.choose_first_run(index);
                    cx.notify();
                }))
        });
    div()
        .flex()
        .gap(px(16.0))
        .children(cards)
        .into_any_element()
}

fn check_again() -> gpui::Stateful<gpui::Div> {
    control("check-again", Role::Button, tr!("Check Claude again, ⏎"))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::ember().opacity(0.5))
        .bg(theme::ember().opacity(0.08))
        .text_size(size_of(12.5))
        .child(dot(theme::ember(), 6.0))
        .child(tr!("Check Claude again to begin"))
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme::accent().opacity(0.6))
                .child(tr!("Check again"))
                .child(keycap(Command::Open.keycap())),
        )
}

fn connect_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    button(id, label)
        .justify_start()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .text_size(size_of(13.0))
        .child(label)
}

fn connect_card(shell: &Shell, key: &str, cx: &mut Context<Shell>) -> gpui::Div {
    orbist_trace::skip!("Pairing card renders private connection details");
    let command = format!("orbist --headless request-desktop {key}");
    let status = shell
        .joining
        .error
        .clone()
        .or_else(|| shell.workspace.home_failure())
        .or_else(|| shell.workspace.service().map(|service| service.text))
        .filter(|text| !text.is_empty());
    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .p(px(24.0))
        .rounded(px(16.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::surface())
        .child(
            control(
                "connect-title",
                Role::Heading,
                tr!("Connect to your other computer"),
            )
            .text_size(size_of(20.0))
            .child(tr!("Connect to your other computer")),
        )
        .child(
            div()
                .text_size(size_of(12.5))
                .text_color(theme::muted())
                .child(tr!(
                    "Run this command on the other computer. Allow this key in Settings → Devices there, then paste the link here."
                )),
        )
        .child(
            mono(command.clone(), 12.5).text_color(theme::muted()),
        )
        .child(
            connect_button("copy-command", tr!("Copy command"))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                }),
        )
        .child(
            control("home-link", Role::Group, tr!("Link from that computer"))
                .font_family(theme::mono())
                .child(Input::new(&shell.joining.link)),
        )
        .child(
            connect_button("connect", tr!("Connect"))
                .border_color(theme::accent().opacity(0.6))
                .child(keycap(Command::Open.keycap()))
                .on_click(cx.listener(|shell, _, window, cx| shell.connect_home(window, cx))),
        )
        .children(status.map(|text| {
            control("connect-status", Role::Alert, text.clone())
                .text_size(size_of(12.5))
                .text_color(theme::ember())
                .child(text)
        }))
}

fn connect(shell: &Shell, key: &str, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Read-only layout of the first-run pairing screen");
    aside(
        tr!("Next step · connect"),
        connect_card(shell, key, cx).into_any_element(),
    )
}

pub fn connect_overlay(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Read-only layout of the reconnect dialog");
    let Some(key) = shell.workspace.desktop_key() else {
        return div().into_any_element();
    };
    super::search_panel::scrim()
        .items_center()
        .child(
            div()
                .w(px(460.0))
                .child(connect_card(shell, &key, cx))
                .child(
                    div().mt(px(8.0)).flex().justify_end().child(
                        connect_button("close-connect", tr!("Close")).on_click(
                            cx.listener(|shell, _, window, cx| shell.dismiss(window, cx)),
                        ),
                    ),
                ),
        )
        .into_any_element()
}

fn aside(title: &'static str, card: AnyElement) -> AnyElement {
    div()
        .w(px(500.0))
        .flex_none()
        .h_full()
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(8.0))
        .px(px(40.0))
        .border_l_1()
        .border_color(theme::hairline())
        .child(heading(title))
        .child(card)
        .into_any_element()
}

fn sign_in() -> AnyElement {
    let chips = Provider::ALL.map(|provider| {
        control(
            gpui::SharedString::from(format!("agent-{}", provider.name())),
            Role::Image,
            provider.name(),
        )
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(28.0))
        .px(px(10.0))
        .rounded_full()
        .border_1()
        .border_color(if provider == Provider::Claude {
            theme::ember()
        } else {
            theme::hairline_strong()
        })
        .child(
            svg()
                .path(provider.mark_path())
                .size(px(13.0))
                .text_color(theme::muted()),
        )
        .child(div().text_size(size_of(11.5)).child(provider.name()))
    });
    let card = div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.0))
        .p(px(24.0))
        .rounded(px(16.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::surface())
        .child(div().w_full().child(mono_back()))
        .child(
            div().size(px(56.0)).child(
                canvas(
                    |_, _, _| (),
                    |bounds, (), window, _| tesseract(bounds.origin, 56.0, 0.0, window),
                )
                .size_full(),
            ),
        )
        .child(
            control("sign-in-title", Role::Heading, tr!("Sign in to begin"))
                .text_size(size_of(20.0))
                .child(tr!("Sign in to begin")),
        )
        .child(
            div()
                .text_size(size_of(11.5))
                .text_center()
                .text_color(theme::muted())
                .child(tr!(
                    "Your first mate runs on a model subscription you already have."
                )),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(px(8.0))
                .children(chips),
        )
        .child(check_again())
        .into_any_element();
    aside(tr!("Next step · sign in"), card)
}

fn mono_back() -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(size_of(12.0))
        .text_color(theme::quiet())
        .child(icon("prev", 12.0, theme::quiet()))
        .child(tr!("Where I live"))
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let mark = control("first-mate", Role::Image, tr!("First mate"))
        .size(px(200.0))
        .rounded_full()
        .shadow(glow(theme::accent().opacity(0.15), 60.0))
        .child(
            canvas(
                |_, _, _| (),
                |bounds, (), window, _| tesseract(bounds.origin, 200.0, 0.0, window),
            )
            .size_full(),
        );
    let question = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(14.0))
        .child(mark)
        .child(
            div()
                .text_size(size_of(40.0))
                .font_weight(FontWeight::LIGHT)
                .child(tr!("Welcome aboard Orbist, Captain")),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .mb(px(18.0))
                .child(
                    div()
                        .text_size(size_of(22.0))
                        .child(tr!("Where should I live?")),
                )
                .child(
                    div()
                        .text_size(size_of(14.0))
                        .text_color(theme::muted())
                        .child(tr!("Pick a computer that stays on as much as possible.")),
                ),
        )
        .child(choices(shell, cx))
        .child(
            div()
                .mt(px(18.0))
                .text_size(size_of(12.5))
                .text_color(theme::quiet())
                .child(tr!(
                    "You can move me to another computer later, in Settings → Devices."
                )),
        );
    if shell.session.first_run_choice() == 0 && !shell.sources().cloud_details().reference {
        return account(shell, cx);
    }
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(chrome::title_bar(shell, cx))
        .child(div().flex_1().min_h_0().flex().child(question).child(
            match shell.workspace.desktop_key() {
                Some(key) if shell.connects_first_run() => connect(shell, &key, cx),
                _ => sign_in(),
            },
        ))
        .child(chrome::status_bar(shell, cx))
        .into_any_element()
}

fn orbit_mark() -> AnyElement {
    control("orbist-mark", Role::Image, tr!("Orbist"))
        .size(px(132.0))
        .child(
            canvas(
                |_, _, _| (),
                |bounds, (), window, _| orbit(bounds.origin, 132.0, window),
            )
            .size_full(),
        )
        .into_any_element()
}

fn bare_bar() -> TitleBar {
    TitleBar::new()
        .h(px(40.0))
        .border_color(theme::clear())
        .bg(theme::clear())
}

fn choice_button(
    view: Option<&CloudView>,
    name: &'static str,
    choice: SignInChoice,
    key: &str,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Sign-in choices are traced when activated");
    let quiet = choice == SignInChoice::Skip;
    let enabled = view.is_none_or(|view| sign_in_enabled(view, &choice));
    let item = if enabled {
        button(name, name)
            .child(name)
            .child(keycap(keycap_for(key)))
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.account_choice(choice.clone(), window, cx);
            }))
    } else {
        super::common::disabled_sign_in(name)
    };
    item.w(px(320.0))
        .h(px(42.0))
        .m(px(5.0))
        .justify_between()
        .px(px(14.0))
        .rounded(px(10.0))
        .text_size(size_of(14.0))
        .when(quiet, |skip| skip.text_color(theme::muted()))
        .when(!quiet, |provider| {
            provider
                .bg(theme::surface())
                .border_1()
                .border_color(theme::hairline_strong())
        })
        .into_any_element()
}

fn import_options() -> gpui::Div {
    orbist_trace::skip!("Static preview commands never access the local home");
    let notice = tr!(
        "Start with defaults or preview an import. Replace the paths before running. Local files may contain secrets or private instructions. Review before sharing."
    );
    let previews = [
        (
            "preview-git",
            tr!("Copy Git preview"),
            "orbist --headless config migrate --source CHECKOUT_PATH --repo NEW_FOLDER --json",
        ),
        (
            "preview-local",
            tr!("Copy local preview"),
            "orbist --headless config migrate --source HOME_PATH --repo NEW_FOLDER --local --json",
        ),
    ];
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .mt(px(16.0))
        .child(
            control("config-notice", Role::Label, notice)
                .max_w(px(410.0))
                .text_size(size_of(13.0))
                .text_center()
                .text_color(theme::muted())
                .child(notice),
        )
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .children(previews.map(|(id, label, command)| {
                    connect_button(id, label)
                        .focusable()
                        .tab_stop(true)
                        .focus(|style| style.border_2().border_color(theme::accent()))
                        .on_action(move |_: &super::Open, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(command.to_owned()));
                            cx.stop_propagation();
                        })
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(command.to_owned()));
                        })
                })),
        )
}

fn add_agent(cx: &mut Context<Shell>) -> gpui::Stateful<gpui::Div> {
    orbist_trace::skip!("The first-run choice and settings navigation record their actions");
    let name = tr!("Work locally and add an agent account");
    button(name, name)
        .mt(px(8.0))
        .text_size(size_of(13.0))
        .text_color(theme::accent())
        .child(name)
        .on_click(cx.listener(|shell, _, window, cx| {
            shell.account_choice(SignInChoice::Skip, window, cx);
            shell.show_settings(crate::pages::SettingsTab::Intelligence, window, cx);
        }))
}

fn account(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Sign-in step render; choices are traced where handled");
    let view = shell.sources().cloud();
    let options = [
        (
            tr!("Continue with GitHub"),
            SignInChoice::GitHub,
            primary_keystroke("1"),
        ),
        (
            tr!("Continue with Google"),
            SignInChoice::Google,
            primary_keystroke("2"),
        ),
        (
            tr!("Skip and work locally"),
            SignInChoice::Skip,
            "escape".to_owned(),
        ),
    ];
    let text = tr!(
        "Find locked workspaces, set up encrypted sync and recover on another computer. Sign-in alone grants no device access. Agent logins stay separate."
    );
    let body = div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(orbit_mark())
        .child(
            control("orbist-wordmark", Role::Label, "orbist")
                .mt(px(-10.0))
                .mb(px(38.0))
                .text_size(size_of(28.0))
                .font_weight(FontWeight::LIGHT)
                .child("orbist"),
        )
        .child(
            control(
                "account-title",
                Role::Heading,
                tr!("Keep your work within reach"),
            )
            .text_size(size_of(28.0))
            .child(tr!("Keep your work within reach")),
        )
        .child(
            control("account-help", Role::Label, text)
                .max_w(px(370.0))
                .mt(px(4.0))
                .mb(px(28.0))
                .text_size(size_of(14.0))
                .line_height(size_of(21.0))
                .text_center()
                .text_color(theme::muted())
                .child(text),
        )
        .children(
            options.map(|(name, choice, key)| choice_button(view.as_ref(), name, choice, &key, cx)),
        )
        .children(
            view.as_ref()
                .and_then(super::common::sign_in_note)
                .map(|note| {
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .max_w(px(370.0))
                        .text_center()
                        .text_size(size_of(13.0))
                        .child(control("signin-note", Role::Label, note).child(note))
                        .child(super::common::setup_steps(
                            "sign-in-setup",
                            tr!("Orbist account"),
                            cx,
                        ))
                }),
        )
        .when(shell.workspace.quotas().is_empty(), |body| {
            body.child(add_agent(cx))
        })
        .children(shell.workspace.desktop_key().map(|_| {
            let name = tr!("Connect to another computer");
            button(name, name)
                .mt(px(8.0))
                .text_size(size_of(13.0))
                .text_color(theme::accent())
                .child(name)
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.session.choose_first_run(1);
                    cx.notify();
                }))
        }))
        .child(import_options())
        .children(shell.pages.cloud.message.map(|message| {
            control("signin-error", Role::Label, message)
                .mt(px(8.0))
                .text_size(size_of(12.5))
                .text_color(theme::ember())
                .child(message)
        }))
        .child(
            div()
                .mt(px(14.0))
                .text_size(size_of(12.0))
                .text_color(theme::quiet())
                .child(tr!("Sign in later in Settings → Devices.")),
        );
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(bare_bar())
        .child(body)
        .into_any_element()
}
