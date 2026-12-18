use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px, svg,
};

use super::super::Shell;
use super::super::common::mark;
use super::super::common::{heading, icon, keycap, mono, size_of};
use super::{Head, act, card, divided, field, label, outline, row, section, titled};
use crate::cues::Cue;
use crate::model::Provider;
use crate::pages::Intent;
use crate::sources::{Secret, SecretBoard};
use crate::theme;

const UNUSED: &str = "not in use";

fn keyring(board: &SecretBoard, cx: &mut Context<Shell>) -> AnyElement {
    let state = if board.unlocked {
        tr!("unlocked")
    } else {
        tr!("locked")
    };
    let title = if board.unlocked {
        tr!("Unlocked")
    } else {
        tr!("Locked")
    };
    card()
        .border_color(theme::accent().opacity(0.4))
        .child(
            row(tr!(
                "Keyring: {a0} · {state}",
                a0 = board.keyring,
                state = state
            ))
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
                tr!(
                    "{a0} · {a1} secrets",
                    a0 = board.keyring,
                    a1 = board.secrets.len()
                ),
            ))
            .child(if board.unlocked {
                mark(Cue::Solid, theme::accent(), 8.0)
            } else {
                mark(Cue::Ring, theme::ember(), 8.0)
            })
            .child(
                outline(
                    tr!("Check again"),
                    tr!("Check again"),
                    Intent::CheckKeyring,
                    cx,
                )
                .child(icon("refresh", 13.0, theme::muted())),
            ),
        )
        .into_any_element()
}

fn add(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let save = act(tr!("Save secret"), Intent::SaveSecret, cx)
        .flex_none()
        .h(px(34.0))
        .px(px(14.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::accent())
        .bg(theme::accent_fill())
        .text_size(size_of(13.0))
        .child(tr!("Save secret"))
        .child(keycap("⏎"));
    card()
        .p(px(12.0))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(field(tr!("Secret name"), &shell.forms.secret_name).w(px(210.0)))
        .child(field(tr!("Secret value"), &shell.forms.secret_value).flex_1())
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
    orbist_trace::skip!("Render credential labels without values");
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
        .when(cfg!(unix), |row| {
            row.child(outline(
                tr!("{name}: Check secret", name = name),
                tr!("Check secret"),
                Intent::CheckSecret(name.clone()),
                cx,
            ))
        })
        .child(
            outline(
                tr!("{name}: Copy value", name = name),
                tr!("Copy value"),
                Intent::CopySecret(name.clone()),
                cx,
            )
            .child(icon("copy", 13.0, theme::muted())),
        )
        .child(
            outline(
                tr!("{name}: End access", name = name),
                tr!("End access"),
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
            .font_family(theme::mono())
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

fn history(confirm: Option<bool>, board: &SecretBoard, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Access counts are private settings data");
    let export = if confirm == Some(true) {
        tr!("Confirm export")
    } else {
        tr!("Export history")
    };
    let delete = if confirm == Some(false) {
        tr!("Confirm delete")
    } else {
        tr!("Delete history")
    };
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
            label(tr!("Reads in 14 days: {total}", total = total))
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(heading(tr!("Reads in 14 days")))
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
                export,
                export,
                if confirm == Some(true) {
                    Intent::ExportHistory
                } else {
                    Intent::ReviewHistory(true)
                },
                cx,
            )
            .child(icon("download", 13.0, theme::muted())),
        )
        .child(
            outline(
                delete,
                delete,
                if confirm == Some(false) {
                    Intent::DeleteHistory
                } else {
                    Intent::ReviewHistory(false)
                },
                cx,
            )
            .border_color(theme::danger_edge())
            .text_color(theme::lava()),
        )
        .child(outline(
            tr!("Stop leftover commands"),
            tr!("Stop leftover commands"),
            Intent::StopJobs,
            cx,
        ))
        .into_any_element()
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    orbist_trace::skip!("Render only access metadata");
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
        .map(|(site, logins)| {
            (
                site.clone(),
                tr!("{site}: {logins} logins", site = site, logins = logins),
            )
        })
        .collect();
    let guarded = chips(
        "shield",
        protected,
        tr!("Protected secrets: open").to_owned(),
        tr!("Show my protected secrets"),
        cx,
    );
    let signed = chips(
        "globe",
        sites,
        tr!("Signed-in sites: open").to_owned(),
        tr!("Show the signed-in sites"),
        cx,
    );
    let pair = div()
        .flex()
        .gap(px(16.0))
        .child(
            div()
                .flex_1()
                .child(section(tr!("Protected secrets"), guarded)),
        )
        .child(
            div()
                .flex_1()
                .child(section(tr!("Signed-in sites"), signed)),
        )
        .into_any_element();
    let move_intent = if shell.sources().intelligence().accounts.is_empty() {
        Intent::NeedsAccount
    } else {
        Intent::Menu("move-secret".into())
    };
    let bring = card().child(
        row(tr!("Bring your secrets over"))
            .child(icon("move", 16.0, theme::quiet()))
            .child(titled(tr!("Bring your secrets over"), ""))
            .child(outline(tr!("Move"), tr!("Move"), move_intent, cx)),
    );
    (
        Head::new(
            tr!("Secrets"),
            tr!("Keys and sign-ins, kept in the keyring and lent for one task."),
        ),
        vec![
            keyring(&board, cx),
            super::quiet(shell.pages.vault_notice.clone().unwrap_or_default()).into_any_element(),
            if shell.pages.menu.as_deref() == Some("move-secret") {
                section(
                    tr!("Copy one secret into the keyring. The source stays unchanged."),
                    add(shell, cx),
                )
            } else {
                section(tr!("Add secret"), add(shell, cx))
            },
            section(tr!("Secrets"), divided(open)),
            pair,
            section(tr!("Move from another tool"), bring),
            section(
                tr!("Access, history & recovery"),
                history(shell.pages.history_confirmation, &board, cx),
            ),
            div()
                .flex()
                .flex_col()
                .children(board.scopes.into_iter().map(super::quiet))
                .into_any_element(),
        ],
    )
}
