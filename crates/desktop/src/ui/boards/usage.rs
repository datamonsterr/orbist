use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Role, SharedString, Styled, div, px, relative,
    svg,
};

use super::super::Shell;
use super::super::common::mark;
use super::super::common::{control, heading, icon, mono, size_of};
use super::{Head, act, card, divided, dropdown, link, row, section, segmented};
use crate::cues::Cue;
use crate::model::Provider;
use crate::pages::{Intent, PageState, UsageView};
use crate::sources::{Amount, CostKind, PERIODS, Shortage, TaskSpend, Tone, UsageBoard};
use crate::theme;

fn part(share: u8) -> gpui::DefiniteLength {
    relative(f32::from(share.min(100)) / 100.0)
}

fn agent(provider: &str) -> AnyElement {
    let path = Provider::ALL
        .into_iter()
        .find(|known| known.name() == provider)
        .map_or("marks/pi.svg", Provider::mark_path);
    svg()
        .path(path)
        .size(px(14.0))
        .flex_none()
        .text_color(theme::muted())
        .into_any_element()
}

fn cost_tag(kind: CostKind) -> Option<&'static str> {
    orbist_trace::skip!("Pure label lookup for reported vs estimated cost");
    match kind {
        CostKind::Reported => Some(tr!("reported")),
        CostKind::Estimated => Some(tr!("estimated")),
        CostKind::Unknown => None,
    }
}

fn dollar_label(amount: &Amount) -> String {
    orbist_trace::skip!("Pure display formatter for a dollar cost with provenance");
    match cost_tag(amount.cost_kind) {
        Some(tag) => tr!("{value}, {tag}", value = amount.cost, tag = tag),
        None => amount.cost.clone(),
    }
}

fn controls(
    shell: &Shell,
    state: &PageState,
    board: &UsageBoard,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Render-only usage controls bar");
    let labelled = |name: &str, body: AnyElement| {
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(heading(name))
            .child(body)
    };
    let shown = segmented(
        tr!("Show usage as"),
        vec![
            (tr!("Tokens").to_owned(), Intent::ShowCost(false)),
            (tr!("Cost").to_owned(), Intent::ShowCost(true)),
        ],
        usize::from(state.usage.dollars),
        cx,
    );
    let period = segmented(
        tr!("Period"),
        PERIODS
            .iter()
            .map(|days| (tr!("{days} days", days = days), Intent::Period(*days)))
            .collect(),
        PERIODS
            .iter()
            .position(|days| *days == board.days)
            .unwrap_or(1),
        cx,
    );
    let works = shell.sources().works();
    let current = works
        .get(state.usage.work)
        .cloned()
        .unwrap_or_else(|| tr!("All").to_owned());
    let options = works
        .into_iter()
        .enumerate()
        .map(|(index, name)| (name, Intent::UsageWork(index)))
        .collect();
    let work = dropdown(tr!("Work"), &current, options, state, cx);
    let wrapped = act(tr!("Wrapped"), Intent::Menu("wrapped".into()), cx)
        .h(px(30.0))
        .px(px(14.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::accent())
        .bg(theme::accent_fill())
        .text_size(size_of(13.0))
        .child(icon("star", 13.0, theme::accent()))
        .child(tr!("Wrapped"));
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(16.0))
        .child(labelled(tr!("Show usage as"), shown))
        .child(labelled(tr!("Period"), period))
        .child(labelled(tr!("Work"), work))
        .child(div().flex_1())
        .child(wrapped)
        .into_any_element()
}

fn totals(board: &UsageBoard, view: UsageView) -> AnyElement {
    orbist_trace::skip!("Render-only usage totals card");
    let total = if view.dollars {
        tr!(
            "Spent: {a0} in {a1} days",
            a0 = dollar_label(&board.total),
            a1 = board.days
        )
    } else {
        tr!(
            "Total: {a0} tokens in {a1} days",
            a0 = board.total.tokens,
            a1 = board.days
        )
    };
    let per_day_spoken = if view.dollars {
        tr!("Per day: {a0}", a0 = dollar_label(&board.per_day))
    } else {
        tr!("Per day: {a0}", a0 = board.per_day.tokens)
    };
    let per_task_spoken = if view.dollars {
        tr!("Per task: {a0}", a0 = dollar_label(&board.per_task))
    } else {
        tr!("Per task: {a0}", a0 = board.per_task.tokens)
    };
    let figures = [
        (tr!("Total"), total, &board.total),
        (tr!("Per day"), per_day_spoken, &board.per_day),
        (tr!("Per task"), per_task_spoken, &board.per_task),
    ]
    .map(|(name, spoken, amount)| {
        let tag = view.dollars.then(|| cost_tag(amount.cost_kind)).flatten();
        control(SharedString::from(spoken.clone()), Role::Group, spoken)
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(heading(name))
            .child(mono(amount.shown(view.dollars).to_owned(), 24.0))
            .children(tag.map(|tag| super::quiet(tag.to_owned())))
    });
    card()
        .flex_row()
        .p(px(16.0))
        .gap(px(16.0))
        .children(figures)
        .into_any_element()
}

fn tokens(count: i128) -> String {
    let amount = if count.abs() >= 1_000_000 {
        let tenths = (count.abs() + 50_000) / 100_000;
        format!(
            "{}{}.{}M",
            if count < 0 { "−" } else { "" },
            tenths / 10,
            tenths % 10
        )
    } else if count.abs() >= 1000 && count % 1000 == 0 {
        format!("{}k", count / 1000)
    } else {
        count.to_string()
    };
    tr!("{amount} tokens", amount = amount)
}

fn savings_filter(source: usize, cx: &mut Context<Shell>) -> AnyElement {
    segmented(
        tr!("Savings source"),
        [tr!("All"), tr!("Orbist"), tr!("CLI hooks")]
            .into_iter()
            .enumerate()
            .map(|(i, name)| (name.to_owned(), Intent::SavingsSource(i)))
            .collect(),
        source,
        cx,
    )
}

fn savings(board: &UsageBoard, source: usize, cx: &mut Context<Shell>) -> AnyElement {
    let selected = board.savings.iter().filter(|row| match source {
        1 => row.hooks.is_empty(),
        2 => !row.hooks.is_empty(),
        _ => true,
    });
    let mut gross = 0;
    let mut delta = 0;
    let mut decision_tokens = Some(0_i128);
    let mut price = Some(0_u128);
    let mut hooks = Vec::new();
    let mut managed = false;
    for row in selected {
        managed |= row.hooks.is_empty();
        for hook in &row.hooks {
            if !hooks.contains(hook) {
                hooks.push(hook.clone());
            }
        }
        gross += i128::from(row.before.saturating_sub(row.after));
        delta += i128::from(row.before) - i128::from(row.after);
        decision_tokens = decision_tokens
            .and_then(|total| Some(total + i128::from(row.input?) + i128::from(row.output?)));
        price = price.and_then(|total| Some(total + u128::from(row.usd_micros?)));
    }
    let net = decision_tokens.map_or_else(
        || tr!("Net incomplete").to_owned(),
        |used| tr!("Net · {value}", value = tokens(delta - used)),
    );
    let spent = decision_tokens.map_or_else(|| tr!("Tokens unknown").to_owned(), tokens);
    let cost = price.map_or_else(
        || tr!("Price unknown").to_owned(),
        |micros| {
            let cents = (micros + 5000) / 10000;
            format!("${}.{:02}", cents / 100, cents % 100)
        },
    );
    let coverage = if hooks.is_empty() {
        tr!("Orbist only").to_owned()
    } else if managed && hooks.len() == 1 {
        tr!("Orbist + 1 CLI").to_owned()
    } else if managed {
        tr!("Orbist + {n} CLIs", n = hooks.len())
    } else {
        tr!("CLI hooks").to_owned()
    };
    let saved = tokens(gross);
    let figures = [
        (
            tr!("Subscription saved"),
            tr!("Estimated subscription savings · {value}", value = saved),
            saved,
            net,
            theme::accent(),
        ),
        (
            tr!("System 1 spend"),
            tr!(
                "System 1 spend · {tokens} · {cost}",
                tokens = spent,
                cost = cost
            ),
            spent,
            cost,
            theme::text(),
        ),
        (
            tr!("Coverage"),
            coverage.clone(),
            coverage,
            hooks.join(", "),
            theme::muted(),
        ),
    ]
    .map(|(name, spoken, value, hint, color)| {
        control(SharedString::from(spoken.clone()), Role::Group, spoken)
            .flex_1()
            .min_w(px(170.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(heading(name))
            .child(mono(value, 18.0).text_color(color))
            .children(
                (!hint.is_empty()).then(|| super::label(hint.clone()).child(super::quiet(hint))),
            )
    });
    card()
        .p(px(16.0))
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(heading(tr!("Estimated savings")))
                .child(savings_filter(source, cx)),
        )
        .child(div().flex().flex_wrap().gap(px(16.0)).children(figures))
        .into_any_element()
}

fn chart(board: &UsageBoard, view: UsageView) -> AnyElement {
    orbist_trace::skip!("Render-only daily usage bar chart");
    let last = board.daily.len().saturating_sub(1);
    let bars = board.daily.iter().enumerate().map(|(index, day)| {
        let shown = if view.dollars {
            dollar_label(&day.amount)
        } else {
            day.amount.tokens.clone()
        };
        let spoken = format!("{}: {shown}", day.date);
        control(("day", index), Role::Image, spoken)
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(
                div()
                    .w_full()
                    .h(part(day.share))
                    .rounded(px(2.0))
                    .bg(if index == last {
                        theme::accent()
                    } else {
                        theme::muted()
                    }),
            )
    });
    let ends = board.daily.first().zip(board.daily.last());
    card()
        .p(px(16.0))
        .gap(px(8.0))
        .children(ends.map(|(_, newest)| {
            let shown = if view.dollars {
                dollar_label(&newest.amount)
            } else {
                newest.amount.tokens.clone()
            };
            div()
                .flex()
                .justify_between()
                .child(mono(newest.date.clone(), 11.0).text_color(theme::muted()))
                .child(mono(shown, 11.0))
        }))
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(if board.daily.len() > 40 { 1.0 } else { 3.0 }))
                .h(px(130.0))
                .children(bars),
        )
        .into_any_element()
}

fn shade(index: usize) -> gpui::Hsla {
    match index {
        0 => theme::muted(),
        1 => theme::accent(),
        2 => theme::muted().opacity(0.7),
        _ => theme::idle(),
    }
}

fn went(board: &UsageBoard) -> AnyElement {
    let bar = div()
        .flex()
        .gap(px(2.0))
        .h(px(10.0))
        .children(board.work.iter().enumerate().map(|(index, work)| {
            div()
                .h_full()
                .w(part(work.share))
                .rounded(px(3.0))
                .bg(shade(index))
        }));
    let keys = board.work.iter().enumerate().map(|(index, work)| {
        let spoken = format!("{}: {}%", work.name, work.share);
        control(("share", index), Role::Label, spoken)
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(size_of(13.0))
            .child(div().size(px(8.0)).rounded(px(2.0)).bg(shade(index)))
            .child(work.name.clone())
            .child(mono(format!("{}%", work.share), 12.0).text_color(theme::quiet()))
    });
    card()
        .p(px(16.0))
        .gap(px(12.0))
        .child(bar)
        .child(div().flex().flex_wrap().gap(px(20.0)).children(keys))
        .into_any_element()
}

fn models(board: &UsageBoard, view: UsageView, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    orbist_trace::skip!("Render-only per-model usage breakdown");
    let rows: Vec<_> = board
        .models
        .iter()
        .enumerate()
        .map(|(index, model)| {
            let value = model.amount.shown(view.dollars).to_owned();
            let spoken_value = if view.dollars {
                dollar_label(&model.amount)
            } else {
                value.clone()
            };
            let tag = view
                .dollars
                .then(|| cost_tag(model.amount.cost_kind))
                .flatten();
            act(
                format!("{}: {spoken_value}", model.model),
                Intent::UsageModel(index),
                cx,
            )
            .justify_start()
            .gap(px(12.0))
            .h(px(44.0))
            .px(px(16.0))
            .child(agent(&model.provider))
            .child(
                mono(model.model.clone(), 12.5)
                    .w(px(160.0))
                    .flex_none()
                    .flex()
                    .justify_center(),
            )
            .child(
                div()
                    .flex_1()
                    .h(px(4.0))
                    .rounded_full()
                    .bg(theme::hover())
                    .child(div().h_full().w(part(model.share)).rounded_full().bg(
                        if index == view.model {
                            theme::accent()
                        } else {
                            theme::muted()
                        },
                    )),
            )
            .children(tag.map(|tag| {
                mono(tag.to_owned(), 11.0)
                    .text_color(theme::quiet())
                    .flex_none()
            }))
            .child(mono(value, 12.5).w(px(60.0)).flex_none())
            .into_any_element()
        })
        .collect();
    let mut blocks = vec![section(
        if view.dollars {
            tr!("Cost per model")
        } else {
            tr!("Tokens per model")
        },
        divided(rows),
    )];
    if let Some(model) = board.models.get(view.model) {
        let details = [
            tr!("Input"),
            tr!("Output"),
            tr!("Cache read"),
            tr!("Cache write"),
        ]
        .into_iter()
        .zip(&model.parts)
        .enumerate()
        .map(|(index, (name, (value, _)))| {
            let spoken = format!("{name}: {value}");
            control(SharedString::from(spoken.clone()), Role::Group, spoken)
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(heading(name))
                .child(mono(value.clone(), 18.0).text_color(if index == 0 {
                    theme::accent()
                } else {
                    theme::text()
                }))
        });
        blocks.push(section(
            &tr!("{a0} details", a0 = model.model),
            card()
                .flex_row()
                .p(px(16.0))
                .gap(px(16.0))
                .children(details)
                .into_any_element(),
        ));
    }
    blocks
}

fn task_row(task: &TaskSpend, view: UsageView) -> AnyElement {
    orbist_trace::skip!("Render-only recent task usage row");
    let color = match task.tone {
        Tone::Fine => theme::accent(),
        Tone::Warning => theme::ember(),
        Tone::Failed => theme::lava(),
    };
    let value = task.amount.shown(view.dollars);
    let tag = view
        .dollars
        .then(|| cost_tag(task.amount.cost_kind))
        .flatten();
    let spoken = if view.dollars {
        match tag {
            Some(tag) => tr!(
                "{a0}: {value}, {tag}",
                a0 = task.title,
                value = value,
                tag = tag
            ),
            None => tr!("{a0}: {value}", a0 = task.title, value = value),
        }
    } else {
        tr!("{a0}: {value} tokens", a0 = task.title, value = value)
    };
    row(spoken)
        .flex_nowrap()
        .min_h(px(44.0))
        .child(mark(Cue::tone(task.tone), color, 7.0))
        .child(
            mono(task.key.clone(), 11.5)
                .w(px(70.0))
                .text_color(theme::quiet()),
        )
        .child(
            div()
                .flex_1()
                .text_size(size_of(13.5))
                .child(task.title.clone()),
        )
        .child(
            mono(task.provider.to_lowercase(), 11.5)
                .w(px(70.0))
                .text_color(theme::quiet()),
        )
        .children(tag.map(|tag| {
            mono(tag.to_owned(), 11.0)
                .text_color(theme::quiet())
                .flex_none()
        }))
        .child(mono(value.to_owned(), 12.5).w(px(56.0)))
        .into_any_element()
}

fn recent(board: &UsageBoard, view: UsageView, cx: &mut Context<Shell>) -> AnyElement {
    let mut tasks: Vec<&TaskSpend> = board.recent.iter().collect();
    if view.costliest {
        tasks.sort_by_key(|task| std::cmp::Reverse(task.rank));
    }
    let shown = if view.all { tasks.len() } else { 5 };
    let sort = segmented(
        tr!("Sort"),
        vec![
            (tr!("Newest").to_owned(), Intent::SortByCost(false)),
            (tr!("Highest cost").to_owned(), Intent::SortByCost(true)),
        ],
        usize::from(view.costliest),
        cx,
    );
    let more = link(
        tr!("Recent tasks: See more"),
        if view.all {
            tr!("See less")
        } else {
            tr!("See more")
        },
        Intent::MoreTasks,
        cx,
    );
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(heading(tr!("Sort")))
                .child(sort),
        )
        .child(divided(
            tasks
                .into_iter()
                .take(shown)
                .map(|task| task_row(task, view))
                .chain([div()
                    .flex()
                    .justify_center()
                    .py(px(10.0))
                    .child(more)
                    .into_any_element()]),
        ))
        .into_any_element()
}

fn shortage(shortage: &Shortage) -> AnyElement {
    let resets = shortage
        .resets
        .clone()
        .unwrap_or_else(|| tr!("time unknown").to_owned());
    let rows = [
        (tr!("Affected"), shortage.affected.clone()),
        (tr!("Shortfall"), shortage.shortfall.clone()),
        (tr!("Resets"), resets),
        (tr!("Remedy"), shortage.remedy.clone()),
    ]
    .map(|(name, value)| {
        let spoken = format!("{name}: {value}");
        control(SharedString::from(spoken.clone()), Role::Group, spoken)
            .flex()
            .gap(px(10.0))
            .text_size(size_of(12.5))
            .child(div().w(px(70.0)).text_color(theme::quiet()).child(name))
            .child(value)
    });
    card()
        .p(px(12.0))
        .gap(px(4.0))
        .border_color(theme::ember().opacity(0.5))
        .children(rows)
        .into_any_element()
}

pub fn view(shell: &Shell, state: &PageState, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    orbist_trace::skip!("Display daily usage without recording task data");
    let view = state.usage;
    let board = shell.sources().usage(state.period, view.work);
    let mut body = vec![controls(shell, state, &board, cx)];
    if let Some(as_of) = &board.stale_as_of {
        let stale_label = tr!("Readings stale");
        let as_of_label = tr!("as of {a0}", a0 = as_of);
        body.push(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(size_of(12.0))
                .text_color(theme::quiet())
                .child(super::label(stale_label).child(mono(stale_label, 12.0)))
                .child("·")
                .child(super::label(as_of_label.clone()).child(mono(as_of_label, 12.0)))
                .into_any_element(),
        );
    }
    if state.menu.as_deref() == Some("wrapped") {
        let recap = board.work.iter().max_by_key(|work| work.share).map_or_else(
            || tr!("No usage in this period").to_owned(),
            |work| {
                tr!(
                    "{name} · {share}% · {tokens} tokens",
                    name = work.name,
                    share = work.share,
                    tokens = board.total.tokens
                )
            },
        );
        body.push(section(
            tr!("Wrapped"),
            card().child(row(recap.clone()).child(heading(&recap))),
        ));
    }
    body.push(totals(&board, view));
    if !board.savings.is_empty() {
        body.push(section(
            tr!("System 1 savings"),
            savings(&board, view.savings_source, cx),
        ));
    }
    body.push(section(tr!("Daily usage"), chart(&board, view)));
    if !board.context_days.is_empty() {
        body.push(section(
            tr!("Prompt cache and context"),
            divided(board.context_days.iter().map(|line| {
                row(line.clone())
                    .child(mono(line.clone(), 12.0))
                    .into_any_element()
            })),
        ));
    }
    body.push(section(tr!("Where it went"), went(&board)));
    body.extend(models(&board, view, cx));
    body.push(section(tr!("Recent tasks"), recent(&board, view, cx)));
    body.extend(board.shortages.iter().map(shortage));
    (
        Head::new(
            tr!("Usage"),
            tr!("What the crew spent, by day, work and model."),
        ),
        body,
    )
}
