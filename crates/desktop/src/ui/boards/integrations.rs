use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px,
};

use super::super::Shell;
use super::super::common::{dot, icon, mono, size_of};
use super::{
    Head, act, card, divided, item, label, link, outline, popup, row, section, switch, tile, titled,
};
use crate::card::mask;
use crate::pages::{Intent, PageState};
use crate::sources::{Identity, Integration, Server};
use crate::theme;

const CONNECT: [(&str, &str); 10] = [
    ("GitHub", "branch"),
    ("GitLab", "gitlab"),
    ("GitHub Enterprise", "building"),
    ("Bitbucket", "bitbucket"),
    ("Google", "google"),
    ("Slack", "hash"),
    ("MCP server", "integrations"),
    ("Notion", "notion"),
    ("Linear", "linear"),
    ("Atlassian", "atlassian"),
];

fn glyph(integration: &Integration) -> &'static str {
    CONNECT
        .iter()
        .find(|(name, _)| *name == integration.name)
        .map_or("integrations", |(_, glyph)| glyph)
}

fn spoken(integration: &Integration) -> (String, String) {
    let name = &integration.name;
    match &integration.server {
        Server::Service => integration.signed_in.as_ref().map_or_else(
            || (format!("{name}: not signed in"), String::new()),
            |user| (format!("{name}: signed in as {user}"), format!("as {user}")),
        ),
        Server::Coordinator { command, host } => (
            format!("{name}: program the coordinator runs on {host}"),
            format!(
                "runs {}",
                command.split_whitespace().next().unwrap_or_default()
            ),
        ),
        Server::Addressed { url } => (format!("{name}: server at {url}"), format!("at {url}")),
        Server::Unknown => (name.clone(), String::new()),
    }
}

fn entries(integration: &Integration, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let name = integration.name.clone();
    let paused = integration.paused;
    let pause = if paused { "Resume" } else { "Pause" };
    [
        (
            "Check now",
            "refresh",
            Intent::CheckIntegration(name.clone()),
        ),
        (pause, "pause", Intent::Pause(name.clone(), !paused)),
        (
            "Edit command",
            "pencil",
            Intent::Ask(format!("Change how {name} is run")),
        ),
        (
            "Sign out and remove",
            "integrations",
            Intent::RemoveIntegration(name.clone()),
        ),
    ]
    .map(|(entry, glyph, intent)| {
        item(format!("{name} menu: {entry}"), glyph, entry, intent, cx)
            .when(entry == "Sign out and remove", |line| {
                line.text_color(theme::lava())
            })
            .into_any_element()
    })
    .into()
}

fn summary(integration: &Integration, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    let name = integration.name.clone();
    let (said, shown) = spoken(integration);
    let total = integration.actions.len();
    let on = integration
        .actions
        .iter()
        .filter(|action| action.on)
        .count();
    let color = if integration.paused {
        theme::idle()
    } else if integration.healthy {
        theme::accent()
    } else {
        theme::ember()
    };
    let health = if integration.paused {
        "paused"
    } else if integration.healthy {
        "healthy"
    } else {
        "failing"
    };
    let dots = integration
        .actions
        .iter()
        .map(|action| {
            dot(
                if action.on {
                    theme::muted()
                } else {
                    theme::hover()
                },
                6.0,
            )
        })
        .collect::<Vec<_>>();
    let menu = format!("menu {name}");
    let open = state.menu.as_deref() == Some(menu.as_str());
    let expanded = state.shown_actions.as_ref() == Some(&name);
    let command = matches!(integration.server, Server::Coordinator { .. }).then(|| {
        link(
            format!("{name}: Show command"),
            "Show command",
            Intent::ShowCommand(name.clone()),
            cx,
        )
    });
    row(said)
        .flex_nowrap()
        .child(tile(glyph(integration), theme::muted()))
        .child(
            label(format!("{name} is {health}"))
                .size(px(8.0))
                .rounded_full()
                .bg(color),
        )
        .child(div().text_size(size_of(14.0)).child(name.clone()))
        .child(mono(shown, 12.0).flex_1().text_color(theme::quiet()))
        .children(command)
        .child(div().flex().gap(px(4.0)).children(dots))
        .child(
            mono(format!("{on} of {total}"), 12.0)
                .w(px(48.0))
                .text_color(theme::quiet()),
        )
        .child(
            div()
                .relative()
                .child(
                    act(format!("{name}: More"), Intent::Menu(menu), cx)
                        .size(px(28.0))
                        .child(icon("dots", 16.0, theme::muted())),
                )
                .children(open.then(|| popup(entries(integration, cx)))),
        )
        .child(
            act(
                format!("{name}: Actions"),
                Intent::ShowActions(name.clone()),
                cx,
            )
            .size(px(28.0))
            .child(icon(
                if expanded { "down" } else { "chevron" },
                12.0,
                theme::quiet(),
            )),
        )
        .into_any_element()
}

fn details(integration: &Integration, cx: &mut Context<Shell>) -> AnyElement {
    let name = integration.name.clone();
    let lines = integration.actions.iter().map(|action| {
        let (spoken, word, color) = if !action.on {
            ("off", "Off", theme::quiet())
        } else if action.ask {
            ("asks first", "Ask me", theme::ember())
        } else {
            ("always allowed", "Always", theme::quiet())
        };
        row(format!("{}: {spoken}", action.name))
            .min_h(px(32.0))
            .py(px(4.0))
            .px(px(0.0))
            .border_b_1()
            .border_color(theme::hairline_faint())
            .child(
                div()
                    .flex_1()
                    .text_size(size_of(13.5))
                    .child(action.name.clone()),
            )
            .child(div().text_size(size_of(12.5)).text_color(color).child(word))
            .child(switch(
                &format!("{name} {}", action.name),
                action.on,
                Intent::SetAction(name.clone(), action.name.clone(), !action.on),
                cx,
            ))
    });
    let lines: Vec<_> = lines.collect();
    let pause = if integration.paused {
        "Resume"
    } else {
        "Pause"
    };
    let foot = div()
        .flex()
        .gap(px(20.0))
        .py(px(8.0))
        .text_size(size_of(13.0))
        .child(
            act(
                format!("{name}: Check now"),
                Intent::CheckIntegration(name.clone()),
                cx,
            )
            .child("Check now"),
        )
        .child(
            act(
                format!("{name}: {pause}"),
                Intent::Pause(name.clone(), !integration.paused),
                cx,
            )
            .child(pause),
        )
        .child(
            act(
                format!("{name}: Edit command"),
                Intent::Ask(format!("Change how {name} is run")),
                cx,
            )
            .child("Edit command"),
        )
        .child(div().flex_1())
        .child(
            act(
                format!("{name}: Sign out and remove"),
                Intent::RemoveIntegration(name.clone()),
                cx,
            )
            .text_color(theme::lava())
            .child("Sign out and remove"),
        );
    div()
        .flex()
        .flex_col()
        .pl(px(58.0))
        .pr(px(16.0))
        .children(lines)
        .child(foot)
        .into_any_element()
}

fn connected(shell: &Shell, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    let rows: Vec<_> = shell
        .sources()
        .integrations()
        .iter()
        .map(|integration| {
            let mut block = div()
                .flex()
                .flex_col()
                .child(summary(integration, state, cx));
            if state.shown_command.as_ref() == Some(&integration.name)
                && let Server::Coordinator { command, .. } = &integration.server
            {
                let line = format!("Command: {}", mask(command));
                block = block.child(
                    label(line.clone())
                        .pl(px(58.0))
                        .pb(px(10.0))
                        .font_family(theme::MONO)
                        .text_size(size_of(12.0))
                        .text_color(theme::muted())
                        .child(line),
                );
            }
            if state.shown_actions.as_ref() == Some(&integration.name) {
                block = block.child(details(integration, cx));
            }
            block.into_any_element()
        })
        .collect();
    divided(rows).into_any_element()
}

fn connect(cx: &mut Context<Shell>) -> AnyElement {
    let tiles = CONNECT.map(|(name, glyph)| {
        act(
            format!("Connect: {name}"),
            Intent::Ask(format!("Connect {name}")),
            cx,
        )
        .justify_start()
        .gap(px(10.0))
        .w(px(145.6))
        .h(px(40.0))
        .px(px(12.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::surface())
        .text_size(size_of(12.5))
        .child(icon(glyph, 14.0, theme::muted()))
        .child(name)
    });
    div()
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .children(tiles)
        .into_any_element()
}

fn identity(who: &Identity, cx: &mut Context<Shell>) -> AnyElement {
    let (on, all) = who.signed_in_on;
    let edit = outline(
        "Commit identity: Edit",
        "Edit",
        Intent::Ask("Change the name and email on my commits".to_owned()),
        cx,
    );
    let mine = divided([
        row(format!("Commit identity: {}, {}", who.name, who.email))
            .child(icon("user", 16.0, theme::quiet()))
            .child(titled(who.name.clone(), who.email.clone()))
            .child(edit)
            .into_any_element(),
        row(format!("GitHub sign-in on other computers: {on} of {all}"))
            .child(icon("monitor", 16.0, theme::quiet()))
            .child(titled("GitHub sign-in on other computers", ""))
            .child(mono(format!("{on} of {all}"), 12.0).text_color(theme::quiet()))
            .into_any_element(),
    ]);
    let notes = format!("{} notes", who.notes);
    let inbox = card().child(
        row(format!("Notes to yourself: {notes}"))
            .child(icon("inbox", 16.0, theme::quiet()))
            .child(titled("Notes to yourself", notes.clone()))
            .child(link(
                "Orbist inbox: Open",
                "Open",
                Intent::Ask("Show my notes to myself".to_owned()),
                cx,
            )),
    );
    div()
        .flex()
        .gap(px(16.0))
        .child(div().flex_1().child(section("Commit identity", mine)))
        .child(div().flex_1().child(section("Orbist inbox", inbox)))
        .into_any_element()
}

fn data(who: &Identity, cx: &mut Context<Shell>) -> AnyElement {
    let rows = [
        ("Delete Google content", who.google_content.clone()),
        ("Delete Orbist Inbox notes", format!("{} notes", who.notes)),
    ]
    .map(|(name, size)| {
        row(format!("{name}: {size}"))
            .child(icon("trash", 16.0, theme::lava()))
            .child(titled(name, ""))
            .child(mono(size, 12.0).text_color(theme::quiet()))
            .child(
                outline(name, "Delete", Intent::Ask(name.to_owned()), cx)
                    .border_color(theme::danger_edge())
                    .text_color(theme::lava()),
            )
            .into_any_element()
    });
    divided(rows).into_any_element()
}

pub fn view(shell: &Shell, state: &PageState, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    let who = shell.sources().identity();
    (
        Head::new(
            "Integrations",
            "What Orbist can reach, and what it may do there.",
        ),
        vec![
            section("Connected", connected(shell, state, cx)),
            section("Connect", connect(cx)),
            identity(&who, cx),
            section("Data", data(&who, cx)),
        ],
    )
}
