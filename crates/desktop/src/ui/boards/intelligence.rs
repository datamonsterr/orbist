use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px,
    relative, svg,
};

use super::super::Shell;
use super::super::common::{control, heading, icon, mono, size_of};
use super::{
    Head, act, divided, dropdown, item, label, link, outline, popup, quiet, row, section,
    segmented, switch, titled,
};
use crate::model::Provider;
use crate::pages::{Intent, PageState, SettingsTab};
use crate::sources::{
    Account, AccountChange, IMAGE_MODELS, IntelligenceBoard, MODELS, ModelBoard, ModelSlot,
    REASONING, ROUTING_MODES, SUMMARIZE,
};
use crate::theme;

const TABS: [(&str, SettingsTab); 4] = [
    ("Accounts", SettingsTab::Intelligence),
    ("Models", SettingsTab::Models),
    ("Routing", SettingsTab::Routing),
    ("Limits", SettingsTab::Limits),
];

fn tabs(current: SettingsTab, cx: &mut Context<Shell>) -> AnyElement {
    let pills = TABS.map(|(name, tab)| {
        let chosen = tab == current;
        act(format!("Tab: {name}"), Intent::Open(tab), cx)
            .h(px(32.0))
            .px(px(16.0))
            .rounded_full()
            .border_1()
            .border_color(if chosen {
                theme::accent()
            } else {
                theme::hairline()
            })
            .text_size(size_of(13.0))
            .text_color(if chosen {
                theme::text()
            } else {
                theme::quiet()
            })
            .child(name)
    });
    div().flex().gap(px(6.0)).children(pills).into_any_element()
}

fn mark(provider: &str, lit: bool) -> AnyElement {
    let path = Provider::ALL
        .into_iter()
        .find(|known| known.name() == provider)
        .map_or("marks/pi.svg", Provider::mark_path);
    let color = if lit { theme::accent() } else { theme::muted() };
    div()
        .flex_none()
        .size(px(34.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(if lit {
            theme::accent()
        } else {
            theme::hairline_strong()
        })
        .bg(theme::raised())
        .child(svg().path(path).size(px(18.0)).text_color(color))
        .into_any_element()
}

fn pace(account: &Account) -> AnyElement {
    let fill = if account.behind() {
        theme::ember()
    } else {
        theme::accent()
    };
    let part = |value: u8| relative(f32::from(value.min(100)) / 100.0);
    div()
        .flex_1()
        .min_w(px(120.0))
        .relative()
        .h(px(4.0))
        .rounded_full()
        .bg(theme::hover())
        .child(
            div()
                .h_full()
                .w(part(account.used))
                .rounded_full()
                .bg(fill.opacity(0.7)),
        )
        .child(
            div()
                .absolute()
                .top(px(-5.0))
                .left(part(account.expected))
                .w(px(2.0))
                .h(px(14.0))
                .bg(fill),
        )
        .into_any_element()
}

fn row_menu(account: &Account, cx: &mut Context<Shell>) -> AnyElement {
    let id = account.id();
    let change = |what| Intent::Account(id.clone(), what);
    let ask = |text: &str| Intent::Ask(format!("{text} {id}"));
    let entries = [
        ("check", "Make active", change(AccountChange::Activate)),
        ("star", "Prefer for crew work", ask("Prefer for crew work:")),
        (
            "pause",
            if account.paused { "Resume" } else { "Paused" },
            change(AccountChange::Pause),
        ),
        ("pencil", "Rename", ask("Rename the account")),
        (
            "refresh",
            "Check for new models",
            ask("Check for new models on"),
        ),
        ("grid", "Model slots", ask("Show the model slots of")),
        ("coin", "Spending budget", ask("Set a spending budget for")),
        (
            "gauge",
            "Allowance reader",
            ask("Change the allowance reader of"),
        ),
        ("monitor", "Use on", ask("Choose the computers that use")),
        (
            "integrations",
            "Disconnect",
            change(AccountChange::Disconnect),
        ),
    ];
    popup(entries.map(|(glyph, name, intent)| {
        item(format!("{id}: {name}"), glyph, name, intent, cx)
            .when(name == "Disconnect", |line| {
                line.text_color(theme::lava())
                    .border_t_1()
                    .border_color(theme::hairline())
            })
            .into_any_element()
    }))
}

fn account_row(account: &Account, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    let id = account.id();
    let others = account.machines.join(", ");
    let reset = account
        .reset
        .clone()
        .unwrap_or_else(|| "no reset".to_owned());
    let standing = if account.behind() {
        "behind"
    } else {
        "on pace or ahead"
    };
    let spoken = format!(
        "{id} pace: {}% used, {}% expected, {standing}, resets {reset}",
        account.used, account.expected
    );
    let menu = format!("menu {id}");
    let open = state.menu.as_deref() == Some(menu.as_str());
    let dim = account.paused;
    row(format!("{id}: {others}"))
        .flex_nowrap()
        .child(mark(&account.provider, account.active))
        .child(
            div()
                .w(px(130.0))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(size_of(14.0))
                        .text_color(if dim { theme::idle() } else { theme::text() })
                        .child(account.name.clone()),
                )
                .child(mono(account.plan.clone(), 11.5).text_color(theme::quiet())),
        )
        .child(
            control(
                gpui::SharedString::from(spoken.clone()),
                gpui::Role::Image,
                spoken,
            )
            .flex_1()
            .flex()
            .items_center()
            .child(pace(account)),
        )
        .child(
            mono(format!("{}%", account.used), 12.5)
                .w(px(40.0))
                .flex_none(),
        )
        .child(
            mono(reset, 12.0)
                .w(px(52.0))
                .flex_none()
                .text_color(theme::quiet()),
        )
        .child(
            div()
                .w(px(8.0))
                .flex_none()
                .children(account.active.then(|| {
                    control(
                        gpui::SharedString::from(format!("active {id}")),
                        gpui::Role::Image,
                        format!("{id}: active"),
                    )
                    .size(px(7.0))
                    .rounded_full()
                    .bg(theme::accent())
                })),
        )
        .child(
            div()
                .relative()
                .flex_none()
                .child(
                    act(format!("{id}: More"), Intent::Menu(menu.clone()), cx)
                        .size(px(28.0))
                        .child(icon("dots", 16.0, theme::muted())),
                )
                .children(open.then(|| row_menu(account, cx))),
        )
        .into_any_element()
}

fn legend() -> AnyElement {
    let key = |color: gpui::Hsla, width: f32, height: f32, text: &str| {
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().w(px(width)).h(px(height)).rounded_full().bg(color))
            .child(quiet(text.to_owned()))
    };
    control(
        "legend",
        gpui::Role::Image,
        "Pace legend: pace, on pace or ahead, behind",
    )
    .flex()
    .gap(px(20.0))
    .child(key(theme::accent(), 2.0, 14.0, "pace"))
    .child(key(theme::accent(), 10.0, 5.0, "on pace or ahead"))
    .child(key(theme::ember(), 10.0, 5.0, "behind"))
    .into_any_element()
}

fn computers(
    board: &IntelligenceBoard,
    state: &PageState,
    cx: &mut Context<Shell>,
) -> Vec<AnyElement> {
    let mut machines: Vec<&str> = Vec::new();
    for account in &board.accounts {
        let home = account
            .machines
            .first()
            .map_or("this computer", String::as_str);
        if !machines.contains(&home) {
            machines.push(home);
        }
    }
    machines
        .into_iter()
        .map(|machine| {
            let rows: Vec<_> = board
                .accounts
                .iter()
                .filter(|account| {
                    account
                        .machines
                        .first()
                        .map_or("this computer", String::as_str)
                        == machine
                })
                .map(|account| account_row(account, state, cx))
                .collect();
            let name = if machine == "this computer" {
                "This computer"
            } else {
                machine
            };
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    control(
                        gpui::SharedString::from(format!("machine-{name}")),
                        gpui::Role::Heading,
                        format!("Computer: {name}"),
                    )
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon("monitor", 13.0, theme::quiet()))
                    .child(heading(name)),
                )
                .child(divided(rows))
                .into_any_element()
        })
        .collect()
}

fn add_accounts(cx: &mut Context<Shell>) -> AnyElement {
    let chips = [
        ("Claude", Some(Provider::Claude)),
        ("Codex", Some(Provider::Codex)),
        ("Antigravity", Some(Provider::Antigravity)),
        ("Cursor", Some(Provider::Cursor)),
        ("Pi", Some(Provider::Pi)),
        ("Custom API", None),
    ]
    .map(|(name, provider)| {
        let glyph = provider.map_or_else(
            || icon("code", 14.0, theme::muted()),
            |provider| {
                svg()
                    .path(provider.mark_path())
                    .size(px(14.0))
                    .text_color(theme::muted())
                    .into_any_element()
            },
        );
        act(
            format!("Add account: {name}"),
            Intent::Ask(format!("Connect a {name} account")),
            cx,
        )
        .h(px(36.0))
        .px(px(14.0))
        .rounded_full()
        .border_1()
        .border_color(theme::hairline_strong())
        .when(provider.is_none(), Styled::border_dashed)
        .text_size(size_of(13.0))
        .child(glyph)
        .child(name)
        .child(icon("plus", 12.0, theme::quiet()))
    });
    div()
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .children(chips)
        .into_any_element()
}

fn models_list(names: &[&str], slot: ModelSlot) -> Vec<(String, Intent)> {
    names
        .iter()
        .map(|name| ((*name).to_owned(), Intent::Model(slot, (*name).to_owned())))
        .collect()
}

fn lined(
    glyph: &str,
    title: &str,
    sub: &str,
    spoken: String,
    controls: Vec<AnyElement>,
) -> AnyElement {
    row(spoken)
        .child(icon(glyph, 16.0, theme::muted()))
        .child(titled(title.to_owned(), sub.to_owned()))
        .children(controls)
        .into_any_element()
}

fn mate(board: &IntelligenceBoard, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    let model = dropdown(
        "First mate model",
        &board.mate_model,
        models_list(&MODELS, ModelSlot::Mate),
        state,
        cx,
    );
    let accounts = board
        .accounts
        .iter()
        .map(|account| {
            (
                account.id(),
                Intent::Account(account.id(), AccountChange::FirstMate),
            )
        })
        .collect();
    let account = dropdown(
        "First mate account",
        &board.mate_account,
        accounts,
        state,
        cx,
    );
    divided([
        lined("cpu", "Model", "", "Setting Model".to_owned(), vec![model]),
        lined(
            "user",
            "Account",
            "",
            "Setting Account".to_owned(),
            vec![account],
        ),
    ])
    .into_any_element()
}

fn accounts_tab(
    state: &PageState,
    shell: &Shell,
    cx: &mut Context<Shell>,
) -> (Head, Vec<AnyElement>) {
    let board = shell.sources().intelligence();
    let mut head = Head::new("Intelligence", "Your AI subscriptions, by computer.");
    head.actions = vec![
        label(format!("Accounts as of {}", board.as_of))
            .font_family(theme::MONO)
            .text_size(size_of(12.0))
            .text_color(theme::quiet())
            .child(format!("as of {}", board.as_of))
            .into_any_element(),
        outline("Refresh", "Refresh", Intent::Refresh, cx)
            .child(icon("refresh", 13.0, theme::muted()))
            .into_any_element(),
    ];
    let mut body = vec![tabs(state.tab, cx), legend()];
    body.extend(computers(&board, state, cx));
    body.push(section("Add account", add_accounts(cx)));
    body.push(section("First mate", mate(&board, state, cx)));
    (head, body)
}

fn levels(board: &ModelBoard, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    let rows: Vec<_> = board
        .levels
        .iter()
        .enumerate()
        .map(|(index, level)| {
            let slot = ModelSlot::Level(index);
            let model = dropdown(
                &format!("{} model", level.name),
                &level.preferred,
                models_list(&MODELS, slot),
                state,
                cx,
            );
            let reasoning = segmented(
                &format!("{} reasoning", level.name),
                REASONING
                    .iter()
                    .enumerate()
                    .map(|(choice, name)| ((*name).to_owned(), Intent::Reasoning(slot, choice)))
                    .collect(),
                REASONING
                    .iter()
                    .position(|name| *name == level.reasoning)
                    .unwrap_or(1),
                cx,
            );
            let glyph = ["level-low", "level-medium", "level-high", "globe"]
                .get(index)
                .copied()
                .unwrap_or("globe");
            let color = if index == 3 {
                theme::accent()
            } else {
                theme::muted()
            };
            row(format!(
                "{}: {} first, then {}",
                level.name, level.fallback, level.preferred
            ))
            .child(icon(glyph, 26.0, color))
            .child(titled(
                level.name.clone(),
                format!("Try {} first", level.fallback),
            ))
            .child(model)
            .child(reasoning)
            .into_any_element()
        })
        .collect();
    divided(rows).into_any_element()
}

fn helpers(board: &ModelBoard, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    let decisions = dropdown(
        "Decisions model",
        &board.decisions,
        models_list(&MODELS, ModelSlot::Decisions),
        state,
        cx,
    );
    let image = dropdown(
        "Image model",
        &board.image,
        models_list(&IMAGE_MODELS, ModelSlot::Image),
        state,
        cx,
    );
    let search = link(
        "Web search: Add search service",
        "Add search service",
        Intent::Ask("Add a search service: ".to_owned()),
        cx,
    )
    .into_any_element();
    let built = mono(board.web_search.clone(), 12.0)
        .text_color(theme::quiet())
        .into_any_element();
    divided([
        lined(
            "cpu",
            "Decisions",
            &board.decisions_uses,
            "Helper: Decisions".to_owned(),
            vec![decisions],
        ),
        lined(
            "globe",
            "Web search",
            "",
            format!("Web search: {}", board.web_search),
            vec![built, search],
        ),
        lined(
            "image",
            "Image generation",
            "",
            "Helper: Image generation".to_owned(),
            vec![image],
        ),
    ])
    .into_any_element()
}

fn routing(board: &ModelBoard, cx: &mut Context<Shell>) -> AnyElement {
    let mode = segmented(
        "Routing mode",
        ROUTING_MODES
            .iter()
            .enumerate()
            .map(|(index, name)| ((*name).to_owned(), Intent::RoutingMode(index)))
            .collect(),
        board.routing_mode,
        cx,
    );
    let compare = vec![
        mono(board.compare.clone(), 12.0)
            .text_color(theme::quiet())
            .into_any_element(),
        link(
            "Compare on: Edit",
            "Edit",
            Intent::Ask("Change what routing compares on: ".to_owned()),
            cx,
        )
        .into_any_element(),
    ];
    divided([
        lined(
            "route",
            "Routing mode",
            "",
            "Setting Routing mode".to_owned(),
            vec![mode],
        ),
        lined(
            "scale",
            "Compare on",
            "",
            format!("Compare on: {}", board.compare),
            compare,
        ),
    ])
    .into_any_element()
}

fn table(board: &ModelBoard, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    let header = div()
        .flex()
        .px(px(16.0))
        .py(px(10.0))
        .child(div().w(px(200.0)).child(heading("Kind of task")))
        .child(div().flex_1().child(heading("Preferred model")))
        .child(div().w(px(150.0)).child(heading("Reasoning")))
        .into_any_element();
    let mut rows = vec![header];
    for (index, task) in board.tasks.iter().enumerate() {
        let slot = ModelSlot::Task(index);
        let glyph = match task.kind.as_str() {
            "Plan" => "bars",
            "Build" => "code",
            "Fix" => "wrench",
            "Research" => "globe",
            _ => "check",
        };
        let model = dropdown(
            &format!("{} model", task.kind),
            &task.model,
            models_list(&MODELS, slot),
            state,
            cx,
        );
        let reasoning = dropdown(
            &format!("{} reasoning", task.kind),
            &task.reasoning,
            REASONING
                .iter()
                .enumerate()
                .map(|(choice, name)| ((*name).to_owned(), Intent::Reasoning(slot, choice)))
                .collect(),
            state,
            cx,
        );
        rows.push(
            row(format!("Task {}", task.kind))
                .flex_nowrap()
                .gap(px(0.0))
                .child(
                    div()
                        .w(px(200.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .text_size(size_of(14.0))
                        .child(icon(glyph, 14.0, theme::quiet()))
                        .child(task.kind.clone()),
                )
                .child(div().flex_1().flex().child(model))
                .child(div().w(px(150.0)).flex().child(reasoning))
                .into_any_element(),
        );
    }
    divided(rows).into_any_element()
}

fn route(board: &ModelBoard) -> AnyElement {
    divided(board.route.iter().map(|(name, value)| {
        row(format!("{name}: {value}"))
            .child(titled(name.clone(), value.clone()))
            .into_any_element()
    }))
    .into_any_element()
}

fn limits(board: &ModelBoard, cx: &mut Context<Shell>) -> AnyElement {
    let amount = act(
        format!("Ask before spending more than ${}", board.ask_above),
        Intent::Ask("Ask me before a task spends more than $".to_owned()),
        cx,
    )
    .h(px(30.0))
    .w(px(120.0))
    .px(px(12.0))
    .justify_between()
    .rounded(px(8.0))
    .border_1()
    .border_color(theme::hairline_strong())
    .font_family(theme::MONO)
    .text_size(size_of(12.5))
    .child(div().text_color(theme::quiet()).child("$"))
    .child(board.ask_above.clone())
    .into_any_element();
    let summarize = segmented(
        "Summarize at",
        SUMMARIZE
            .iter()
            .enumerate()
            .map(|(index, name)| ((*name).to_owned(), Intent::Summarize(index)))
            .collect(),
        board.summarize,
        cx,
    );
    let reporting = switch(
        "Usage reporting",
        board.reporting,
        Intent::Reporting(!board.reporting),
        cx,
    );
    let skills = vec![
        mono(board.skills.clone(), 12.0)
            .text_color(theme::quiet())
            .into_any_element(),
        link(
            "Global instructions and skills: Edit",
            "Edit",
            Intent::Ask("Edit the global instructions and skills".to_owned()),
            cx,
        )
        .into_any_element(),
    ];
    divided([
        lined(
            "coin",
            "Ask before a task spends more than",
            "",
            "Setting Spending".to_owned(),
            vec![amount],
        ),
        lined(
            "layers",
            "Summarize long conversations at",
            "",
            format!(
                "Summarize at {}",
                SUMMARIZE.get(board.summarize).copied().unwrap_or("")
            ),
            vec![summarize],
        ),
        lined(
            "pulse",
            "Usage reporting",
            "",
            "Setting Usage reporting".to_owned(),
            vec![reporting],
        ),
        lined(
            "book",
            "Global instructions and skills",
            "",
            format!("Global instructions and skills: {}", board.skills),
            skills,
        ),
    ])
    .into_any_element()
}

pub fn view(shell: &Shell, state: &PageState, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    if state.tab == SettingsTab::Intelligence {
        return accounts_tab(state, shell, cx);
    }
    let board = shell.sources().models();
    let head = Head::new(
        "Intelligence",
        "Which model does what, and when to ask you.",
    );
    let mut body = vec![tabs(state.tab, cx)];
    let all = state.tab == SettingsTab::Models;
    if all {
        body.push(section("Levels", levels(&board, state, cx)));
        body.push(section("Helpers", helpers(&board, state, cx)));
    }
    if all || state.tab == SettingsTab::Routing {
        body.push(section("Task routing", routing(&board, cx)));
        body.push(table(&board, state, cx));
    }
    if state.tab == SettingsTab::Routing {
        body.push(section("The latest route", route(&board)));
    }
    if all || state.tab == SettingsTab::Limits {
        body.push(section("Limits", limits(&board, cx)));
    }
    (head, body)
}
