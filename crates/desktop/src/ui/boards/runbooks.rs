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
        format!("{}: View", runbook.name),
        "View",
        Intent::Ask(format!("Show the runbook {}", runbook.name)),
        cx,
    )
    .px(px(0.0));
    let badge = runbook.experimental.then(|| {
        label(format!("{}: experimental", runbook.name))
            .px(px(6.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme::ember().opacity(0.5))
            .font_family(theme::MONO)
            .text_size(size_of(11.0))
            .text_color(theme::ember())
            .child("experimental")
    });
    card()
        .w(px(WIDTH))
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
                .text_size(size_of(14.0))
                .text_color(if on { theme::text() } else { theme::muted() })
                .child(runbook.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .text_size(size_of(12.5))
                .text_color(theme::quiet())
                .child(runbook.hint.clone()),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(view)
                .children(badge),
        )
        .into_any_element()
}

fn grid(tiles: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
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
                        "Approval: Approve",
                        "Approve",
                        Intent::ApproveProposal,
                        cx,
                    ))
                    .child(outline(
                        "Approval: Dismiss",
                        "Dismiss",
                        Intent::DismissProposal,
                        cx,
                    ))
                })
                .into_any_element()
        })
        .collect();
    let wording = field("Rule wording", &shell.wording)
        .px(px(16.0))
        .py(px(8.0))
        .into_any_element();
    Some(section(
        "Remember this?",
        divided(rows.into_iter().chain([wording])),
    ))
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    let books = shell.sources().runbooks();
    let built = books.iter().filter(|book| !book.yours).count();
    let mine = books.len() - built;
    let mut head = Head::new(
        "Runbooks",
        "Written guidance your first mate follows. Turn off what you do not want.",
    );
    let count = format!("{built} built in · {mine} yours");
    head.actions = vec![
        label(count.clone())
            .font_family(theme::MONO)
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
            "Make your own",
            Intent::Ask("Write a runbook about ".to_owned()),
            cx,
        )
        .flex_col()
        .w(px(WIDTH))
        .min_h(px(HEIGHT))
        .rounded(px(12.0))
        .border_1()
        .border_dashed()
        .border_color(theme::hairline_strong())
        .text_size(size_of(13.0))
        .child(icon("plus", 18.0, theme::accent()))
        .child("Make your own")
        .into_any_element(),
    );
    let folder = card().child(
        row(format!("Your runbooks folder: {RUNBOOK_FOLDER}"))
            .child(icon("folder", 16.0, theme::quiet()))
            .child(
                titled("Your runbooks folder", "")
                    .child(mono(RUNBOOK_FOLDER, 12.0).text_color(theme::quiet())),
            )
            .child(outline(
                "Open folder",
                "Open folder",
                Intent::Ask("Open my runbooks folder".to_owned()),
                cx,
            )),
    );
    let mut body: Vec<AnyElement> = proposal(shell, cx).into_iter().collect();
    body.push(section("Built in", grid(built_in)));
    body.push(section("Yours", grid(yours)));
    body.push(section("Folder", folder));
    (head, body)
}
