use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px,
};

use super::super::Shell;
use super::super::common::{icon, mono, size_of};
use super::{Head, act, card, divided, field, label, link, outline, row, section, switch, titled};
use crate::pages::Intent;
use crate::sources::{RUNBOOK_FOLDER, Runbook};
use crate::theme;

const WIDTH: f32 = 244.0;
const HEIGHT: f32 = 148.0;

fn tile(runbook: &Runbook, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Renders available runbook controls");
    let on = runbook.on;
    let glyph = div()
        .size(px(30.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(9.0))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::raised())
        .child(icon(
            runbook.icon,
            15.0,
            if on { theme::accent() } else { theme::quiet() },
        ));
    let toggle = switch(
        &runbook.name,
        on,
        Intent::ToggleRunbook(runbook.name.clone()),
        cx,
    );
    let view = link(
        tr!("{a0}: View", a0 = runbook.name),
        tr!("View"),
        Intent::Ask(tr!("Show the runbook {a0}", a0 = runbook.name)),
        cx,
    )
    .px(px(0.0));
    let badge = runbook.experimental.then(|| {
        label(tr!("{a0}: experimental", a0 = runbook.name))
            .px(px(6.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme::ember().opacity(0.5))
            .font_family(theme::mono())
            .text_size(size_of(11.0))
            .text_color(theme::ember())
            .child(tr!("experimental"))
    });
    card()
        .w(px(WIDTH))
        .max_w_full()
        .min_h(px(HEIGHT))
        .p(px(12.0))
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(glyph)
                .child(toggle),
        )
        .child(
            div()
                .min_w_0()
                .text_size(size_of(14.0))
                .text_color(if on { theme::text() } else { theme::muted() })
                .child(runbook.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(size_of(12.5))
                .text_color(theme::quiet())
                .child(runbook.hint.clone()),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_between()
                .items_center()
                .gap(px(6.0))
                .child(view)
                .children((!runbook.yours).then(|| {
                    link(
                        format!("{}: {}", runbook.name, tr!("Make your own")),
                        tr!("Make your own"),
                        Intent::CopyRunbook(runbook.name.clone()),
                        cx,
                    )
                }))
                .children(badge),
        )
        .into_any_element()
}

fn grid(tiles: Vec<AnyElement>) -> AnyElement {
    orbist_trace::skip!("Lays out the runbook tiles");
    div()
        .flex()
        .flex_wrap()
        .min_w_0()
        .gap(px(10.0))
        .children(tiles)
        .into_any_element()
}

fn proposal(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let facts = shell.sources().proposal()?;
    let rows: Vec<_> = facts
        .into_iter()
        .map(|fact| {
            let spoken = format!("{}: {}", fact.label, fact.value);
            let approval = fact.label == "Approval";
            row(spoken)
                .min_h(px(36.0))
                .py(px(6.0))
                .child(
                    div()
                        .w(px(100.0))
                        .text_size(size_of(12.5))
                        .text_color(theme::quiet())
                        .child(fact.label),
                )
                .child(div().flex_1().text_size(size_of(13.0)).child(fact.value))
                .when(approval, |line| {
                    line.child(outline(
                        tr!("Approval: Approve"),
                        tr!("Approve"),
                        Intent::ApproveProposal,
                        cx,
                    ))
                    .child(outline(
                        tr!("Approval: Dismiss"),
                        tr!("Dismiss"),
                        Intent::DismissProposal,
                        cx,
                    ))
                })
                .into_any_element()
        })
        .collect();
    let wording = field(tr!("Rule wording"), &shell.wording)
        .px(px(16.0))
        .py(px(8.0))
        .into_any_element();
    Some(section(
        tr!("Remember this?"),
        divided(rows.into_iter().chain([wording])),
    ))
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    orbist_trace::skip!(
        "Renders runbooks, suggestions, and learned preferences from current state"
    );
    let books = shell.sources().runbooks();
    let built = books.iter().filter(|book| !book.yours).count();
    let mine = books.len() - built;
    let mut head = Head::new(
        tr!("Runbooks"),
        tr!("Written guidance your first mate follows. Turn off what you do not want."),
    );
    let count = tr!(
        "{built} built in · {mine} yours",
        built = built,
        mine = mine
    );
    head.actions = vec![
        label(count.clone())
            .font_family(theme::mono())
            .text_size(size_of(12.0))
            .text_color(theme::quiet())
            .child(count)
            .into_any_element(),
    ];
    let shelved = |mine: bool, cx: &mut Context<Shell>| {
        books
            .iter()
            .filter(|book| book.yours == mine)
            .map(|book| tile(book, cx))
            .collect::<Vec<_>>()
    };
    let built_in = shelved(false, cx);
    let mut yours = shelved(true, cx);
    yours.push(
        act(
            tr!("Make your own"),
            Intent::Ask(tr!("Write a runbook about ").to_owned()),
            cx,
        )
        .flex_col()
        .w(px(WIDTH))
        .max_w_full()
        .min_h(px(HEIGHT))
        .rounded(px(12.0))
        .border_1()
        .border_dashed()
        .border_color(theme::hairline_strong())
        .text_size(size_of(13.0))
        .child(icon("plus", 18.0, theme::accent()))
        .child(tr!("Make your own"))
        .into_any_element(),
    );
    let folder = card().child(
        row(tr!(
            "Your runbooks folder: {RUNBOOK_FOLDER}",
            RUNBOOK_FOLDER = RUNBOOK_FOLDER
        ))
        .child(icon("folder", 16.0, theme::quiet()))
        .child(
            titled(tr!("Your runbooks folder"), "")
                .child(mono(RUNBOOK_FOLDER, 12.0).text_color(theme::quiet())),
        )
        .child(outline(
            tr!("Open folder"),
            tr!("Open folder"),
            Intent::Ask(tr!("Open my runbooks folder").to_owned()),
            cx,
        )),
    );
    let mut body = vec![section(tr!("Built in"), grid(built_in))];
    body.push(section(tr!("Yours"), grid(yours)));
    body.push(section(tr!("Folder"), folder));
    body.extend(proposal(shell, cx));
    body.extend(live_suggestions(shell, cx));
    body.extend(learned_preferences(shell, cx));
    (head, body)
}

fn live_suggestions(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    orbist_trace::skip!("Renders live advice suggestions from repeated corrections and failures");
    let items = shell.sources().suggestions();
    if items.is_empty() {
        return None;
    }
    let rows: Vec<AnyElement> = items
        .into_iter()
        .map(|item| {
            let spoken = tr!(
                "{kind}: {subject} ({evidence})",
                kind = item.kind,
                subject = item.subject,
                evidence = item.evidence
            );
            row(spoken)
                .min_h(px(36.0))
                .py(px(6.0))
                .child(titled(
                    format!("{}: {}", item.kind, item.subject),
                    format!("{} · {}", item.evidence, item.scope),
                ))
                .child(outline(
                    tr!("{subject}: This project", subject = item.subject),
                    tr!("This project"),
                    Intent::ApproveSuggestion {
                        project: item.project,
                        kind: item.kind.clone(),
                        subject: item.subject.clone(),
                        personal: false,
                        receipt: item.receipt.clone(),
                    },
                    cx,
                ))
                .child(outline(
                    tr!("{subject}: All projects", subject = item.subject),
                    tr!("All projects"),
                    Intent::ApproveSuggestion {
                        project: item.project,
                        kind: item.kind.clone(),
                        subject: item.subject.clone(),
                        personal: true,
                        receipt: item.receipt,
                    },
                    cx,
                ))
                .child(outline(
                    tr!("{subject}: Dismiss", subject = item.subject),
                    tr!("Dismiss"),
                    Intent::DismissSuggestion {
                        project: item.project,
                        kind: item.kind,
                        subject: item.subject,
                    },
                    cx,
                ))
                .into_any_element()
        })
        .collect();
    Some(section(tr!("Suggestions"), divided(rows)))
}

fn learned_preferences(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    orbist_trace::skip!("Renders active preferences with undo and promotion actions");
    let prefs = shell.sources().active_preferences();
    if prefs.is_empty() {
        return None;
    }
    let rows: Vec<AnyElement> = prefs
        .into_iter()
        .map(|pref| {
            let reach = if pref.personal {
                tr!("All projects")
            } else {
                tr!("This project")
            };
            let mut line = row(tr!("Preference: {a0}", a0 = pref.text))
                .min_h(px(36.0))
                .py(px(6.0))
                .child(titled(pref.text.clone(), reach.to_owned()));
            if !pref.personal {
                line = line.child(outline(
                    tr!("{a0}: Promote", a0 = pref.text),
                    tr!("Promote"),
                    Intent::PromotePreference(pref.receipt.clone()),
                    cx,
                ));
            }
            line.child(outline(
                tr!("{a0}: Undo", a0 = pref.text),
                tr!("Undo"),
                Intent::UndoPreference(pref.receipt),
                cx,
            ))
            .into_any_element()
        })
        .collect();
    Some(section(tr!("Learned preferences"), divided(rows)))
}
