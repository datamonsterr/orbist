use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px, svg,
};

use super::super::Shell;
use super::super::common::{dot, heading, icon, keycap, mono, size_of};
use super::{Head, act, card, divided, field, label, outline, row, section, titled};
use crate::model::Provider;
use crate::pages::Intent;
use crate::sources::{Secret, SecretBoard};
use crate::theme;

const UNUSED: &str = "not in use";

fn keyring(board: &SecretBoard, cx: &mut Context<Shell>) -> AnyElement {
    let state = if board.unlocked { "unlocked" } else { "locked" };
    let title = if board.unlocked { "Unlocked" } else { "Locked" };
    card()
        .border_color(theme::accent().opacity(0.4))
        .child(
            row(format!("Keyring: {} · {state}", board.keyring))
                .child(
                    div()
                        .size(px(36.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.0))
                        .bg(theme::accent_fill())
                        .child(icon("lock", 18.0, theme::accent())),
                )
                .child(titled(
                    title,
                    format!("{} · {} secrets", board.keyring, board.secrets.len()),
                ))
                .child(dot(
                    if board.unlocked {
                        theme::accent()
                    } else {
                        theme::ember()
                    },
                    8.0,
                ))
                .child(
                    outline("Check again", "Check again", Intent::CheckKeyring, cx).child(icon(
                        "refresh",
                        13.0,
                        theme::muted(),
                    )),
                ),
        )
        .into_any_element()
}

fn add(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let save = act("Save secret", Intent::SaveSecret, cx)
        .flex_none()
        .h(px(34.0))
        .px(px(14.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::accent())
        .bg(theme::accent_fill())
        .text_size(size_of(13.0))
        .child("Save secret")
        .child(keycap("⏎"));
    card()
        .p(px(12.0))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(field("Secret name", &shell.forms.secret_name).w(px(210.0)))
        .child(field("Secret value", &shell.forms.secret_value).flex_1())
        .child(save)
        .into_any_element()
}

fn agent(note: &str) -> &'static str {
    Provider::ALL
        .into_iter()
        .find(|provider| note.starts_with(&provider.name().to_lowercase()))
        .map_or("marks/codex.svg", Provider::mark_path)
}

fn secret(secret: &Secret, cx: &mut Context<Shell>) -> AnyElement {
    let used = secret.use_note != UNUSED;
    let name = secret.name.clone();
    row(format!("{name}: {}", secret.use_note))
        .flex_nowrap()
        .child(icon("secrets", 16.0, theme::quiet()))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .gap(px(12.0))
                        .child(mono(name.clone(), 13.5))
                        .child(mono("••••••••", 13.5).text_color(theme::idle())),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg()
                                .path(agent(&secret.use_note))
                                .size(px(12.0))
                                .text_color(theme::quiet()),
                        )
                        .child(
                            div()
                                .text_size(size_of(12.5))
                                .text_color(theme::quiet())
                                .child(secret.use_note.clone()),
                        ),
                ),
        )
        .child(
            outline(
                format!("{name}: Copy value"),
                "Copy value",
                Intent::CopySecret(name.clone()),
                cx,
            )
            .child(icon("copy", 13.0, theme::muted())),
        )
        .child(
            outline(
                format!("{name}: End access"),
                "End access",
                Intent::EndAccess(name),
                cx,
            )
            .when(!used, |button| button.text_color(theme::idle())),
        )
        .into_any_element()
}

fn chips(
    glyph: &str,
    names: Vec<(String, String)>,
    spoken: String,
    ask: &str,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let count = names.len();
    let chips = names.into_iter().map(|(name, said)| {
        label(said)
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme::hairline())
            .font_family(theme::MONO)
            .text_size(size_of(11.5))
            .text_color(theme::muted())
            .child(name)
    });
    let open = act(spoken, Intent::Ask(ask.to_owned()), cx)
        .h(px(24.0))
        .px(px(4.0))
        .child(mono(count.to_string(), 12.0))
        .child(icon("chevron", 11.0, theme::quiet()));
    card()
        .child(
            row(ask.to_owned())
                .flex_nowrap()
                .child(icon(glyph, 16.0, theme::quiet()))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(chips),
                )
                .child(open),
        )
        .into_any_element()
}

fn history(board: &SecretBoard, cx: &mut Context<Shell>) -> AnyElement {
    let most = board.reads.iter().copied().max().unwrap_or(1).max(1);
    let bars = board.reads.iter().map(|reads| {
        div()
            .w(px(10.0))
            .h(px(30.0 * f32::from(*reads) / f32::from(most)))
            .rounded(px(2.0))
            .bg(if *reads == most {
                theme::accent()
            } else {
                theme::muted()
            })
    });
    let total: u32 = board.reads.iter().map(|reads| u32::from(*reads)).sum();
    card()
        .p(px(16.0))
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .child(
            label(format!("Reads in 14 days: {total}"))
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(heading("Reads in 14 days"))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(3.0))
                        .h(px(30.0))
                        .children(bars),
                ),
        )
        .child(
            outline(
                "Export history",
                "Export history",
                Intent::Ask("Export the secret access history".to_owned()),
                cx,
            )
            .child(icon("download", 13.0, theme::muted())),
        )
        .child(
            outline(
                "Delete history",
                "Delete history",
                Intent::DeleteHistory,
                cx,
            )
            .border_color(theme::danger_edge())
            .text_color(theme::lava()),
        )
        .into_any_element()
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    let board = shell.sources().secrets();
    let open: Vec<_> = board
        .secrets
        .iter()
        .filter(|entry| !entry.protected)
        .map(|entry| secret(entry, cx))
        .collect();
    let protected = board
        .secrets
        .iter()
        .filter(|entry| entry.protected)
        .map(|entry| {
            (
                entry.name.clone(),
                format!("{}: {}", entry.name, entry.use_note),
            )
        })
        .collect();
    let sites = board
        .sites
        .iter()
        .map(|(site, logins)| (site.clone(), format!("{site}: {logins} logins")))
        .collect();
    let guarded = chips(
        "shield",
        protected,
        "Protected secrets: open".to_owned(),
        "Show my protected secrets",
        cx,
    );
    let signed = chips(
        "globe",
        sites,
        "Signed-in sites: open".to_owned(),
        "Show the signed-in sites",
        cx,
    );
    let pair = div()
        .flex()
        .gap(px(16.0))
        .child(div().flex_1().child(section("Protected secrets", guarded)))
        .child(div().flex_1().child(section("Signed-in sites", signed)))
        .into_any_element();
    let bring = card().child(
        row("Bring your secrets over")
            .child(icon("move", 16.0, theme::quiet()))
            .child(titled("Bring your secrets over", ""))
            .child(outline(
                "Move",
                "Move",
                Intent::Ask("Bring my secrets over from ".to_owned()),
                cx,
            )),
    );
    (
        Head::new(
            "Secrets",
            "Keys and sign-ins, kept in the keyring and lent for one task.",
        ),
        vec![
            keyring(&board, cx),
            section("Add secret", add(shell, cx)),
            section("Secrets", divided(open)),
            pair,
            section("Move from another tool", bring),
            section("Access, history & recovery", history(&board, cx)),
        ],
    )
}
