use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Role, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};

use super::super::Shell;
use super::super::common::mark;
use super::super::common::{control, dot, heading, icon, keycap, mono, size_of};
use super::{
    Head, act, card, divided, dropdown, field, label, outline, row, section, switch, tile, titled,
};
use crate::cues::{Cue, RuleState};
use crate::pages::{Intent, PageState, SettingsTab};
use crate::sources::{FREQUENCIES, Rule, ZONES};
use crate::theme;

fn state_dot(rule: &Rule) -> AnyElement {
    let (state, color) = match rule.state() {
        "On" => (RuleState::On, theme::accent()),
        "Draft" => (RuleState::Draft, theme::quiet()),
        "Paused" => (RuleState::Paused, theme::idle()),
        _ => (RuleState::Changed, theme::ember()),
    };
    mark(Cue::rule(state), color, 8.0)
}

fn pill(text: &str) -> AnyElement {
    mono(text.to_owned(), 11.5)
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(theme::hairline())
        .text_color(theme::muted())
        .into_any_element()
}

fn entry(index: usize, rule: &Rule, cx: &mut Context<Shell>) -> AnyElement {
    let on = rule.state() == "On";
    let when = if rule.state() == "Draft" && rule.name != "Morning review" {
        tr!("Draft").to_owned()
    } else {
        rule.next_run.clone()
    };
    let spoken = format!(
        "{}: {}, {}, {}",
        rule.name,
        rule.project,
        rule.next_run,
        rule.state()
    );
    let open = act(
        tr!("{a0}: Open", a0 = rule.name),
        Intent::Open(SettingsTab::AutomationRule(index)),
        cx,
    )
    .size(px(24.0))
    .child(icon("chevron", 12.0, theme::quiet()));
    row(spoken)
        .flex_nowrap()
        .child(tile(
            rule.icon,
            if on { theme::accent() } else { theme::quiet() },
        ))
        .child(
            div()
                .flex_1()
                .text_size(size_of(14.0))
                .text_color(if on { theme::text() } else { theme::muted() })
                .child(rule.name.clone()),
        )
        .child(pill(&rule.project))
        .child(
            mono(when, 12.0)
                .w(px(120.0))
                .flex_none()
                .text_color(theme::quiet()),
        )
        .child(state_dot(rule))
        .child(open)
        .into_any_element()
}

fn kept(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let processes = shell.sources().processes();
    if processes.is_empty() {
        return None;
    }
    let rows: Vec<_> = processes
        .into_iter()
        .map(|process| {
            row(format!(
                "{}: {}, {}",
                process.name, process.checked, process.computer
            ))
            .child(icon("terminal", 16.0, theme::quiet()))
            .child(titled(process.name.clone(), process.checked.clone()))
            .child(pill(&process.computer))
            .child(outline(
                tr!("{a0}: Check", a0 = process.name),
                tr!("Check"),
                Intent::CheckProcess(process.name.clone()),
                cx,
            ))
            .child(
                outline(
                    tr!("{a0}: Remove", a0 = process.name),
                    tr!("Remove"),
                    Intent::RemoveProcess(process.name),
                    cx,
                )
                .border_color(theme::danger_edge())
                .text_color(theme::lava()),
            )
            .into_any_element()
        })
        .collect();
    Some(section(tr!("Kept running"), divided(rows)))
}

fn heavy_section(shell: &Shell) -> Option<AnyElement> {
    orbist_trace::skip!("Pure render of heavy command allowlist, host load, and hook outcome");
    let heavy = shell.sources().heavy_summary()?;
    let load = tr!(
        "CPU {cpu}% · {ram} MiB",
        cpu = heavy.cpu_percent,
        ram = heavy.ram_mib
    );
    let allowed = if heavy.allowlist.is_empty() {
        tr!("None configured").to_owned()
    } else {
        heavy.allowlist.join(", ")
    };
    let mut rows = vec![
        row(format!("{}: {load}", tr!("Host load")))
            .child(icon("terminal", 16.0, theme::quiet()))
            .child(titled(tr!("Host load"), load))
            .into_any_element(),
        row(format!("{}: {allowed}", tr!("Allowed commands")))
            .child(icon("shield", 16.0, theme::quiet()))
            .child(titled(tr!("Allowed commands"), allowed))
            .into_any_element(),
    ];
    if heavy.last_command.is_some() || heavy.hook_failure.is_some() {
        let outcome = match (&heavy.hook_failure, heavy.last_succeeded) {
            (Some(failure), _) => tr!("Hook: {failure}", failure = failure),
            (None, Some(true)) => tr!("Succeeded").to_owned(),
            (None, Some(false)) => tr!("Failed").to_owned(),
            (None, None) => tr!("Vetoed").to_owned(),
        };
        let command = heavy
            .last_command
            .unwrap_or_else(|| tr!("Last heavy task").to_owned());
        let color = if heavy.hook_failure.is_some() || heavy.last_succeeded == Some(false) {
            theme::lava()
        } else {
            theme::quiet()
        };
        rows.push(
            row(format!("{command}: {outcome}"))
                .child(icon("alert", 16.0, color))
                .child(titled(command, outcome))
                .into_any_element(),
        );
    }
    Some(section(tr!("Heavy tasks"), divided(rows)))
}

fn service_section(
    shell: &Shell,
    state: &PageState,
    cx: &mut Context<Shell>,
) -> Option<AnyElement> {
    orbist_trace::skip!("Pure render of macOS background service reporting and confirmation");
    let service = shell.sources().background_service()?;
    if !service.supported {
        return None;
    }
    let note = match service.authorized {
        None => tr!("macOS has not confirmed permission yet"),
        Some(false) => tr!("macOS denied permission to restart fseventsd"),
        Some(true) => tr!("fseventsd background indexing can be restarted on macOS"),
    };
    let detail = service
        .last_action
        .map_or_else(|| note.to_owned(), |last| format!("{note} · {last}"));
    let mut rows = Vec::new();
    let mut entry = row(format!("{}: {detail}", tr!("macOS fseventsd")))
        .child(icon("shield", 16.0, theme::quiet()))
        .child(titled(tr!("macOS fseventsd"), detail));
    if !state.confirming_fsevents {
        entry = entry.child(outline(
            tr!("Restart fseventsd"),
            tr!("Restart fseventsd"),
            Intent::PromptFsevents,
            cx,
        ));
    }
    rows.push(entry.into_any_element());
    if state.confirming_fsevents {
        rows.push(
            row(tr!("Restart fseventsd on this Mac?").to_owned())
                .child(icon("alert", 16.0, theme::ember()))
                .child(
                    div()
                        .flex_1()
                        .text_size(size_of(13.0))
                        .child(tr!("Restart fseventsd on this Mac?")),
                )
                .child(outline(
                    tr!("Cancel"),
                    tr!("Cancel"),
                    Intent::CancelFsevents,
                    cx,
                ))
                .child(
                    outline(
                        tr!("Confirm restart"),
                        tr!("Confirm restart"),
                        Intent::ConfirmFsevents,
                        cx,
                    )
                    .border_color(theme::danger_edge())
                    .text_color(theme::lava()),
                )
                .into_any_element(),
        );
    }
    Some(section(tr!("Background services"), divided(rows)))
}

pub fn list(shell: &Shell, state: &PageState, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    orbist_trace::skip!("Pure render of Automation settings board; actions dispatch intents");
    let rules = shell.sources().rules();
    orbist_trace::skip!("Render automation and inbox rows");
    let all_paused = shell.sources().all_paused();
    let mut head = Head::new(
        tr!("Automation"),
        tr!("Work your first mate starts on its own."),
    );
    let pause = if all_paused {
        Intent::ResumeAll
    } else {
        Intent::PauseAll
    };
    head.actions = vec![
        div()
            .text_size(size_of(13.0))
            .text_color(theme::muted())
            .child(tr!("Pause all"))
            .into_any_element(),
        switch(tr!("Pause all"), all_paused, pause, cx),
    ];
    let wanted = shell.forms.search.read(cx).value().to_lowercase();
    let search = field(tr!("Search automations"), &shell.forms.search)
        .flex_1()
        .flex()
        .items_center()
        .gap(px(8.0));
    let new = act(tr!("New automation"), Intent::CreateRule, cx)
        .h(px(34.0))
        .px(px(16.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::accent())
        .bg(theme::accent_fill())
        .text_size(size_of(13.0))
        .child(icon("plus", 13.0, theme::text()))
        .child(tr!("New automation"))
        .child(keycap("N"));
    let rows: Vec<_> = rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| rule.name.to_lowercase().contains(&wanted))
        .map(|(index, rule)| entry(index, rule, cx))
        .collect();
    let mut body = vec![
        div()
            .flex()
            .gap(px(10.0))
            .child(search)
            .child(new)
            .into_any_element(),
        section(tr!("Automations"), divided(rows)),
    ];
    let inbox = shell.sources().inbox();
    if !inbox.is_empty() {
        body.push(section(
            tr!("Inbox"),
            divided(inbox.into_iter().map(|text| {
                row(text.clone())
                    .child(div().child(text))
                    .into_any_element()
            })),
        ));
    }
    body.extend(kept(shell, cx));
    body.extend(heavy_section(shell));
    body.extend(service_section(shell, state, cx));
    (head, body)
}

const TABS: [&str; 3] = ["Setup", "History", "Notes"];

fn tabs(current: usize, cx: &mut Context<Shell>) -> AnyElement {
    let items = TABS.into_iter().enumerate().map(|(index, name)| {
        let chosen = index == current;
        act(
            tr!("Tab: {name}", name = crate::locale::shown(name)),
            Intent::RuleTab(index),
            cx,
        )
        .h(px(34.0))
        .px(px(4.0))
        .rounded(px(0.0))
        .border_b_1()
        .border_color(if chosen {
            theme::accent()
        } else {
            theme::clear()
        })
        .text_size(size_of(14.0))
        .text_color(if chosen {
            theme::text()
        } else {
            theme::quiet()
        })
        .child(name)
    });
    div()
        .flex()
        .gap(px(20.0))
        .border_b_1()
        .border_color(theme::hairline())
        .children(items)
        .into_any_element()
}

fn formed(name: &str, body: AnyElement) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(div().w(px(120.0)).flex_none().child(heading(name)))
        .child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(body),
        )
        .into_any_element()
}

fn form(
    shell: &Shell,
    index: usize,
    rule: &Rule,
    state: &PageState,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Render automation editor");
    let (frequency, _) = rule.schedule();
    let choose = |names: &[&str], make: fn(String) -> crate::sources::RuleChoice| {
        names
            .iter()
            .map(|name| {
                (
                    (*name).to_owned(),
                    Intent::SetRule(index, make((*name).to_owned())),
                )
            })
            .collect::<Vec<_>>()
    };
    let every = dropdown(
        tr!("Frequency"),
        frequency,
        choose(&FREQUENCIES, crate::sources::RuleChoice::Frequency),
        state,
        cx,
    );
    let zone = dropdown(
        tr!("Time zone"),
        &rule.zone,
        choose(&ZONES, crate::sources::RuleChoice::Zone),
        state,
        cx,
    );
    let projects: Vec<String> = shell
        .sources()
        .projects()
        .into_iter()
        .map(|settings| settings.project.name)
        .collect();
    let names: Vec<&str> = projects.iter().map(String::as_str).collect();
    let project = dropdown(
        tr!("Project"),
        &rule.project,
        choose(&names, crate::sources::RuleChoice::Project),
        state,
        cx,
    );
    let time = field(tr!("Time"), &shell.forms.time).w(px(110.0));
    let when = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .child(every)
        .child(div().text_color(theme::quiet()).child(tr!("at")))
        .child(time)
        .child(zone)
        .into_any_element();
    let minutes = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(12.0))
        .child(project)
        .child(
            div()
                .child(tr!("Default branch"))
                .child(shell.sources().branch(index)),
        )
        .child(div().flex_1())
        .child(heading(tr!("Minutes between runs")))
        .child(field(tr!("Minutes between runs"), &shell.forms.minutes).w(px(80.0)))
        .into_any_element();
    card()
        .p(px(16.0))
        .gap(px(16.0))
        .child(formed(tr!("When"), when))
        .child(formed(
            tr!("What happens"),
            field(tr!("What happens"), &shell.forms.what)
                .flex_1()
                .into_any_element(),
        ))
        .child(formed(
            tr!("Only if"),
            field(tr!("Only if"), &shell.forms.only_if)
                .flex_1()
                .into_any_element(),
        ))
        .child(div().h(px(1.0)).bg(theme::hairline()))
        .child(formed(tr!("Project"), minutes))
        .into_any_element()
}

const WEEK: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

fn week(rule: &Rule) -> AnyElement {
    let (every, time) = rule.schedule();
    let runs: Vec<&str> = WEEK
        .into_iter()
        .filter(|day| every == "every day" || every.ends_with(day))
        .collect();
    let spoken = tr!(
        "Runs on {a0} at {time}",
        a0 = runs
            .iter()
            .map(|day| crate::locale::shown(day))
            .collect::<Vec<_>>()
            .join(", "),
        time = time
    );
    let days = WEEK.into_iter().enumerate().map(|(index, day)| {
        let on = runs.contains(&day);
        let today = index == 0;
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(size_of(10.5))
                    .text_color(if today {
                        theme::accent()
                    } else {
                        theme::quiet()
                    })
                    .child(
                        crate::locale::shown(day)
                            .chars()
                            .take(3)
                            .collect::<String>()
                            .to_uppercase(),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(48.0))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(if today {
                        theme::accent()
                    } else {
                        theme::hairline_faint()
                    })
                    .when(on, |tile| {
                        tile.child(dot(
                            if today {
                                theme::accent()
                            } else {
                                theme::muted()
                            },
                            7.0,
                        ))
                    }),
            )
            .child(mono(if on { time } else { "–" }.to_owned(), 11.0).text_color(theme::quiet()))
    });
    control(SharedString::from(spoken.clone()), Role::Image, spoken)
        .flex()
        .gap(px(8.0))
        .p(px(12.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::surface())
        .children(days)
        .into_any_element()
}

fn exact(rule: &Rule, state: &PageState) -> AnyElement {
    let declared = rule.declared();
    let preview = state
        .rule
        .preview
        .clone()
        .filter(|preview| *preview != declared);
    let line = |name: &str, value: String| {
        let spoken = format!("{name}: {value}");
        control(SharedString::from(spoken.clone()), Role::Group, spoken)
            .flex()
            .gap(px(12.0))
            .text_size(size_of(13.0))
            .child(div().w(px(120.0)).flex_none().child(heading(name)))
            .child(div().flex_1().child(value))
    };
    card()
        .p(px(16.0))
        .gap(px(10.0))
        .child(line(tr!("Exact text"), declared))
        .children(preview.map(|preview| line(tr!("Preview"), preview)))
        .child(line(tr!("State"), rule.state().to_owned()))
        .into_any_element()
}

fn actions(index: usize, rule: &Rule, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Render rule pause and approval controls");
    let pause = if rule.paused {
        tr!("Resume")
    } else {
        tr!("Pause")
    };
    let turn_on = (rule.state() != "On" && !rule.paused).then(|| {
        act(tr!("Turn on"), Intent::TurnOn(index), cx)
            .h(px(34.0))
            .px(px(16.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme::accent())
            .bg(theme::accent_fill())
            .text_size(size_of(13.0))
            .child(tr!("Turn on…"))
            .child(keycap(if cfg!(target_os = "macos") {
                "⌘⏎"
            } else {
                tr!("Ctrl ⏎")
            }))
    });
    div()
        .flex()
        .gap(px(10.0))
        .child(outline(
            tr!("Preview"),
            tr!("Preview"),
            Intent::PreviewRule(index),
            cx,
        ))
        .child(outline(
            tr!("Save draft"),
            tr!("Save draft"),
            Intent::SaveRule(index),
            cx,
        ))
        .children(turn_on)
        .child(outline(
            pause,
            pause,
            Intent::PauseRule(index, !rule.paused),
            cx,
        ))
        .child(div().flex_1())
        .child(
            outline(tr!("Delete"), tr!("Delete"), Intent::DeleteRule(index), cx)
                .border_color(theme::danger_edge())
                .text_color(theme::lava())
                .child(icon("trash", 13.0, theme::lava())),
        )
        .into_any_element()
}

fn history(shell: &Shell, index: usize) -> AnyElement {
    let runs = shell.sources().history(index);
    if runs.is_empty() {
        return label(tr!("No runs yet"))
            .text_size(size_of(13.0))
            .text_color(theme::quiet())
            .child(tr!("No runs yet"))
            .into_any_element();
    }
    divided(runs.into_iter().map(|(day, what)| {
        row(format!("{day}: {what}"))
            .child(mono(day, 12.0).w(px(80.0)).text_color(theme::quiet()))
            .child(div().text_size(size_of(13.0)).child(what))
            .into_any_element()
    }))
    .into_any_element()
}

pub fn rule(
    shell: &Shell,
    index: usize,
    state: &PageState,
    cx: &mut Context<Shell>,
) -> Option<(Head, Vec<AnyElement>)> {
    orbist_trace::skip!("Renders the rule page from the saved rule");
    let rule = shell.sources().rules().into_iter().nth(index)?;
    let mut head = Head::new(rule.name.clone(), "");
    head.beside = vec![state_dot(&rule), pill(&rule.project)];
    head.actions = vec![
        div()
            .text_size(size_of(13.0))
            .text_color(theme::quiet())
            .child(rule.state())
            .into_any_element(),
    ];
    let mut body = vec![tabs(state.rule.tab, cx)];
    match state.rule.tab {
        1 => body.push(history(shell, index)),
        2 => {
            let notes = shell.sources().notes(index);
            body.push(
                card()
                    .p(px(16.0))
                    .child(label(notes.clone()).text_size(size_of(13.0)).child(notes))
                    .into_any_element(),
            );
        }
        _ => {
            body.push(form(shell, index, &rule, state, cx));
            body.push(section(tr!("Next 7 days"), week(&rule)));
            body.push(exact(&rule, state));
            body.push(actions(index, &rule, cx));
        }
    }
    Some((head, body))
}
