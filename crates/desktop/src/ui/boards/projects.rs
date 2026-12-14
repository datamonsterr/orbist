use gpui::{
    AnyElement, BoxShadow, Context, Hsla, IntoElement, ParentElement, Styled, canvas, div, point,
    prelude::FluentBuilder, px,
};

use super::super::Shell;
use super::super::common::{dot, icon, mono, size_of};
use super::super::draw::Brush;
use super::{
    Head, act, card, divided, field, label, link, outline, row, section, segmented, titled,
};
use crate::pages::{Intent, PageState, SettingsTab};
use crate::sources::{AUTONOMY, COST_LIMITS, DELIVERIES, ProjectChange, ProjectSettings, RIGOR};
use crate::theme;

const DELIVERY_GLYPHS: [&str; 3] = ["pr", "merge", "batch"];
const DELIVERY_NOTES: [&str; 3] = ["Opened for review", "Merged here", "Grouped into one"];

fn repositories(count: usize) -> String {
    match count {
        0 => "no repository".to_owned(),
        1 => "1 repository".to_owned(),
        many => format!("{many} repositories"),
    }
}

fn square(child: impl IntoElement) -> gpui::Div {
    div()
        .flex_none()
        .size(px(32.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::raised())
        .child(child)
}

fn count(value: u8, color: Hsla) -> Option<gpui::Div> {
    (value > 0).then(|| {
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(dot(color, 7.0))
            .child(mono(value.to_string(), 12.0).text_color(color))
    })
}

fn project_row(index: usize, settings: &ProjectSettings, cx: &mut Context<Shell>) -> AnyElement {
    let project = &settings.project;
    let name = project.name.clone();
    let initial = name
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    let repos = project.repositories.len();
    let delivery = DELIVERY_GLYPHS.get(settings.delivery).copied();
    let delivery = delivery.filter(|_| repos > 0).map(|glyph| {
        let way = DELIVERIES.get(settings.delivery).copied().unwrap_or("");
        label(format!("{name} delivers {way}")).child(icon(glyph, 15.0, theme::quiet()))
    });
    let counts = label(format!(
        "{name}: {} working, {} waiting",
        settings.working, settings.waiting
    ))
    .w(px(80.0))
    .flex()
    .justify_end()
    .gap(px(10.0))
    .children(count(settings.working, theme::accent()))
    .children(count(settings.waiting, theme::ember()));
    row(format!("{name}: {}", repositories(repos)))
        .flex_nowrap()
        .child(square(mono(initial, 13.0)))
        .child(
            titled(name.clone(), "")
                .child(mono(project.folder.clone(), 11.5).text_color(theme::quiet())),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(icon("repo", 13.0, theme::quiet()))
                .child(mono(repos.to_string(), 12.0).text_color(theme::quiet())),
        )
        .child(div().w(px(20.0)).children(delivery))
        .child(counts)
        .child(
            act(
                format!("{name}: Open"),
                Intent::Open(SettingsTab::ProjectPage(index)),
                cx,
            )
            .size(px(24.0))
            .child(icon("chevron", 12.0, theme::quiet())),
        )
        .into_any_element()
}

fn choice(
    (glyph, title, sub, intent): (&str, &str, &str, Intent),
    lead: bool,
    cx: &mut Context<Shell>,
) -> AnyElement {
    act(format!("Add: {title}"), intent, cx)
        .justify_start()
        .w(px(374.0))
        .h(px(68.0))
        .px(px(14.0))
        .gap(px(12.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(if lead {
            theme::accent()
        } else {
            theme::hairline()
        })
        .bg(theme::surface())
        .child(square(icon(
            glyph,
            15.0,
            if lead {
                theme::accent()
            } else {
                theme::muted()
            },
        )))
        .child(titled(title.to_owned(), sub.to_owned()))
        .into_any_element()
}

const FOLDER_FORM: &str = "add folder";

fn add(shell: &Shell, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    let ask = |text: &str| Intent::Ask(text.to_owned());
    let tiles = [
        (
            "search",
            "Find a repo",
            "Look through your repos",
            ask("Find a repository of mine called "),
        ),
        (
            "link",
            "Paste a GitHub link",
            "Clone it here",
            ask("Clone this repository: "),
        ),
        (
            "folder",
            "Folder on this computer",
            "Use what is already there",
            Intent::Menu(FOLDER_FORM.to_owned()),
        ),
        (
            "spark",
            "New project",
            "Start from nothing",
            ask("Start a new project called "),
        ),
        (
            "move",
            "Migrate a kunchenguid/firstmate setup",
            "Bring your projects over",
            ask("Migrate my kunchenguid/firstmate setup"),
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, tile)| choice(tile, index == 0, cx))
    .collect::<Vec<_>>();
    let key = card()
        .w(px(374.0))
        .h(px(68.0))
        .px(px(14.0))
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .child(square(icon("hash", 15.0, theme::muted())))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(div().text_size(size_of(12.5)).child("Task key"))
                .child(field("Task key", &shell.forms.task_key)),
        )
        .into_any_element();
    let open = state.menu.as_deref() == Some(FOLDER_FORM);
    let form = card()
        .flex_row()
        .flex_wrap()
        .items_center()
        .p(px(12.0))
        .gap(px(10.0))
        .child(field("Folder to add", &shell.new_folder).flex_1())
        .child(field("Goal of the project", &shell.new_goal).flex_1())
        .child(outline(
            "New project: Add project",
            "Add project",
            Intent::AddProject,
            cx,
        ));
    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(12.0))
                .children(tiles)
                .child(key),
        )
        .children(open.then_some(form))
        .into_any_element()
}

pub fn list(shell: &Shell, state: &PageState, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    let rows: Vec<_> = shell
        .sources()
        .projects()
        .iter()
        .enumerate()
        .map(|(index, settings)| project_row(index, settings, cx))
        .collect();
    let home = shell.sources().projects_home();
    let lives = card().child(
        row(format!("New projects go in {home}"))
            .child(icon("folder", 16.0, theme::quiet()))
            .child(titled("New projects go in", ""))
            .child(mono(home.clone(), 12.0).text_color(theme::quiet()))
            .child(outline(
                "Choose folder",
                "Choose folder",
                Intent::Ask("Keep new projects in ".to_owned()),
                cx,
            ))
            .child(link(
                "Use default",
                "Use default",
                Intent::Ask("Keep new projects in the default folder".to_owned()),
                cx,
            )),
    );
    let mut head = Head::new(
        "Projects",
        "One line each. Open a project for its settings.",
    );
    head.actions = vec![
        act("Close settings", Intent::Close, cx)
            .gap(px(8.0))
            .px(px(14.0))
            .h(px(32.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme::accent())
            .child(icon("x", 12.0, theme::text()))
            .child(div().text_size(size_of(13.0)).child("Close"))
            .into_any_element(),
    ];
    (
        head,
        vec![
            section("Your projects", divided(rows)),
            section("Add project", add(shell, state, cx)),
            section("Where they live", lives),
        ],
    )
}

fn detail(glyph: &str, name: &str, value: &str, extra: Vec<AnyElement>) -> AnyElement {
    spoken_detail(glyph, name, name, value, extra)
}

fn spoken_detail(
    glyph: &str,
    spoken: &str,
    name: &str,
    value: &str,
    extra: Vec<AnyElement>,
) -> AnyElement {
    row(format!("{spoken}: {value}"))
        .child(icon(glyph, 15.0, theme::quiet()))
        .child(
            div()
                .flex_1()
                .text_size(size_of(14.0))
                .child(name.to_owned()),
        )
        .child(mono(value.to_owned(), 12.0).text_color(theme::muted()))
        .children(extra)
        .into_any_element()
}

fn details(
    shell: &Shell,
    index: usize,
    settings: &ProjectSettings,
    state: &PageState,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let project = &settings.project;
    let renaming = state.menu.as_deref() == Some("rename");
    let value = if renaming {
        vec![
            field("Project name", &shell.forms.rename)
                .w(px(220.0))
                .into_any_element(),
            outline("Name: Rename", "Rename", Intent::RenameProject(index), cx).into_any_element(),
        ]
    } else {
        vec![
            act("Name: Edit", Intent::Menu("rename".to_owned()), cx)
                .child(mono(project.name.clone(), 12.0).text_color(theme::muted()))
                .into_any_element(),
        ]
    };
    let rename = row(format!("Name: {}", project.name))
        .child(icon("user", 15.0, theme::quiet()))
        .child(div().flex_1().text_size(size_of(14.0)).child("Name"))
        .children(value)
        .into_any_element();
    let scope = link(
        "Scope: Edit",
        "Edit",
        Intent::Ask(format!("Change what {} is for: ", project.name)),
        cx,
    )
    .into_any_element();
    let mut rows = vec![
        rename,
        spoken_detail("scope", "Goal", "Scope", &project.goal, vec![scope]),
        detail("folder", "Folder", &project.folder, Vec::new()),
    ];
    if !project.repositories.is_empty() {
        rows.push(detail(
            "globe",
            "Where it lives",
            &settings.remote,
            Vec::new(),
        ));
        rows.push(detail(
            "branch",
            "Working branch",
            &settings.working_branch,
            Vec::new(),
        ));
        rows.push(detail(
            "branch",
            "Default branch",
            &settings.default_branch,
            Vec::new(),
        ));
    }
    divided(rows).into_any_element()
}

fn repository_rows(settings: &ProjectSettings, cx: &mut Context<Shell>) -> AnyElement {
    let project = &settings.project;
    let mut rows: Vec<AnyElement> = project
        .repositories
        .iter()
        .map(|repository| {
            row(format!("Delivery target: {repository}"))
                .child(icon("repo", 15.0, theme::quiet()))
                .child(titled(repository.clone(), ""))
                .child(mono(project.folder.clone(), 12.0).text_color(theme::muted()))
                .child(outline(
                    format!("{repository}: Move"),
                    "Move",
                    Intent::Ask(format!("Move the repository {repository} to ")),
                    cx,
                ))
                .into_any_element()
        })
        .collect();
    rows.push(
        row("Add a repository")
            .child(icon("plus", 15.0, theme::quiet()))
            .child(titled("Add a repository", ""))
            .child(outline(
                "Add a repository: Add",
                "Add",
                Intent::Ask(format!("Add a repository to {}: ", project.name)),
                cx,
            ))
            .into_any_element(),
    );
    divided(rows).into_any_element()
}

fn tags(
    shell: &Shell,
    index: usize,
    settings: &ProjectSettings,
    state: &PageState,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let mut rows: Vec<AnyElement> = settings
        .project
        .tags
        .iter()
        .map(|tag| {
            row(format!("Tag: {tag}"))
                .child(icon("tag", 15.0, theme::quiet()))
                .child(titled(tag.clone(), settings.tag_note(tag).to_owned()))
                .child(link(
                    format!("{tag}: Edit"),
                    "Edit",
                    Intent::Ask(format!("Change the tag {tag}: ")),
                    cx,
                ))
                .into_any_element()
        })
        .collect();
    let adding = state.menu.as_deref() == Some("add tag");
    let (spoken, intent) = if adding {
        ("Add a tag: Save", Intent::TagProject(index))
    } else {
        ("Add a tag: Add", Intent::Menu("add tag".to_owned()))
    };
    rows.push(
        row("Add a tag")
            .child(icon("plus", 15.0, theme::quiet()))
            .child(titled("Add a tag", ""))
            .children(adding.then(|| field("New tag", &shell.forms.tag).w(px(220.0))))
            .child(outline(spoken, "Add", intent, cx))
            .into_any_element(),
    );
    divided(rows).into_any_element()
}

fn drawing(delivery: usize, color: Hsla) -> AnyElement {
    let wire = theme::hairline_strong();
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let base = Brush::solid(bounds.origin, 2.0, wire);
            base.polyline(&[(20.0, 58.0), (150.0, 58.0)], false, window);
            let line = Brush::solid(bounds.origin, 2.0, color);
            line.polyline(
                &[(45.0, 58.0), (60.0, 22.0), (105.0, 22.0), (120.0, 58.0)],
                false,
                window,
            );
            for spot in [(60.0, 22.0), (105.0, 22.0), (120.0, 58.0)] {
                line.disc(spot, 3.5, window);
            }
            match delivery {
                1 => line.polyline(
                    &[(130.0, 45.0), (136.0, 51.0), (148.0, 38.0)],
                    false,
                    window,
                ),
                2 => {
                    for start in [60.0, 80.0] {
                        line.polyline(&[(start, 58.0), (105.0, 22.0)], false, window);
                    }
                }
                _ => {}
            }
        },
    )
    .w(px(170.0))
    .h(px(72.0))
    .into_any_element()
}

fn deliveries(index: usize, picked: usize, cx: &mut Context<Shell>) -> AnyElement {
    let tiles =
        DELIVERIES
            .into_iter()
            .zip(DELIVERY_NOTES)
            .enumerate()
            .map(|(delivery, (name, note))| {
                let current = delivery == picked;
                let chosen = if current { ", chosen" } else { "" };
                let tile = act(
                    format!("Delivery: {name}"),
                    Intent::Delivery(index, delivery),
                    cx,
                )
                .flex_col()
                .flex_1()
                .gap(px(4.0))
                .p(px(12.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(if current {
                    theme::accent()
                } else {
                    theme::hairline()
                })
                .bg(theme::surface())
                .child(drawing(
                    delivery,
                    if current {
                        theme::accent()
                    } else {
                        theme::idle()
                    },
                ))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .justify_between()
                        .child(div().text_size(size_of(13.5)).child(name))
                        .children(current.then(|| icon("check", 13.0, theme::accent()))),
                )
                .child(
                    label(format!("{name}{chosen}"))
                        .w_full()
                        .text_size(size_of(12.0))
                        .text_color(theme::quiet())
                        .child(note),
                );
                tile.when(current, |tile| {
                    tile.shadow(vec![BoxShadow {
                        color: theme::accent().opacity(0.35),
                        offset: point(px(0.0), px(0.0)),
                        blur_radius: px(16.0),
                        spread_radius: px(0.0),
                        inset: false,
                    }])
                })
            });
    div()
        .flex()
        .gap(px(10.0))
        .children(tiles)
        .into_any_element()
}

fn setting(glyph: &str, name: &str, spoken: String, control: AnyElement) -> AnyElement {
    row(spoken)
        .child(icon(glyph, 15.0, theme::quiet()))
        .child(titled(name.to_owned(), ""))
        .child(control)
        .into_any_element()
}

fn choices(names: [&str; 3], intent: impl Fn(usize) -> Intent) -> Vec<(String, Intent)> {
    names
        .iter()
        .enumerate()
        .map(|(index, name)| ((*name).to_owned(), intent(index)))
        .collect()
}

fn rigor(index: usize, settings: &ProjectSettings, cx: &mut Context<Shell>) -> AnyElement {
    let rigor = segmented(
        "Rigor",
        choices(RIGOR, |rigor| {
            Intent::Project(index, ProjectChange::Rigor(rigor))
        }),
        settings.rigor,
        cx,
    );
    let spoken = format!(
        "Rigor, {} chosen",
        RIGOR.get(settings.rigor).copied().unwrap_or("")
    );
    divided([setting("shield", "Rigor", spoken, rigor)]).into_any_element()
}

fn crew(index: usize, settings: &ProjectSettings, cx: &mut Context<Shell>) -> AnyElement {
    let autonomy = segmented(
        "Autonomy",
        choices(AUTONOMY, |value| Intent::Autonomy(index, value)),
        settings.autonomy,
        cx,
    );
    divided([
        setting("user", "Autonomy", "Setting Autonomy".to_owned(), autonomy),
        detail("doc", "Instructions", &settings.instructions, Vec::new()),
        detail("doc", "Specification", &settings.spec, Vec::new()),
        detail("usage", "Priority", &settings.priority, Vec::new()),
    ])
    .into_any_element()
}

fn runs(index: usize, settings: &ProjectSettings, cx: &mut Context<Shell>) -> AnyElement {
    let change = link(
        "Runs on: Change",
        "Change",
        Intent::Ask("Choose where this project runs".to_owned()),
        cx,
    )
    .into_any_element();
    let manage = link(
        "Accounts: Manage",
        "Manage",
        Intent::Open(SettingsTab::Intelligence),
        cx,
    )
    .into_any_element();
    let limit = segmented(
        "Cost limit",
        choices(COST_LIMITS, |limit| {
            Intent::Project(index, ProjectChange::CostLimit(limit))
        }),
        settings.cost_limit,
        cx,
    );
    let spoken = format!(
        "Cost limit, {} chosen",
        COST_LIMITS.get(settings.cost_limit).copied().unwrap_or("")
    );
    divided([
        detail("monitor", "Runs on", &settings.runs_on, vec![change]),
        detail(
            "user",
            "Accounts",
            &format!("{} accounts", settings.accounts),
            vec![manage],
        ),
        setting("coin", "Cost limit", spoken, limit),
    ])
    .into_any_element()
}

fn removal(index: usize, name: &str, cx: &mut Context<Shell>) -> AnyElement {
    card()
        .child(
            row(format!(
                "Remove {name}: your repositories stay where they are"
            ))
            .child(icon("trash", 15.0, theme::lava()))
            .child(
                titled(
                    format!("Remove {name}"),
                    "Your repositories stay where they are",
                )
                .text_color(theme::lava()),
            )
            .child(
                outline(
                    format!("{name}: Remove"),
                    "Remove",
                    Intent::Project(index, ProjectChange::Remove),
                    cx,
                )
                .border_color(theme::danger_edge())
                .text_color(theme::lava()),
            ),
        )
        .into_any_element()
}

pub fn page(
    shell: &Shell,
    index: usize,
    state: &PageState,
    cx: &mut Context<Shell>,
) -> Option<(Head, Vec<AnyElement>)> {
    let settings = shell.sources().projects().into_iter().nth(index)?;
    let name = settings.project.name.clone();
    let mut head = Head::new(
        name.clone(),
        "Where its work lives and how changes leave it.",
    );
    head.back = Some(("Projects", Intent::Open(SettingsTab::Projects)));
    let mut body = vec![section(
        "Details",
        details(shell, index, &settings, state, cx),
    )];
    let git = !settings.project.repositories.is_empty();
    if git {
        body.push(section("Repositories", repository_rows(&settings, cx)));
    }
    body.push(section("Tags", tags(shell, index, &settings, state, cx)));
    if git {
        body.push(section(
            "Where changes go",
            deliveries(index, settings.delivery, cx),
        ));
    }
    body.push(section("Rigor", rigor(index, &settings, cx)));
    body.push(section("Runs on", runs(index, &settings, cx)));
    body.push(section("How the crew works", crew(index, &settings, cx)));
    body.push(section("Remove", removal(index, &name, cx)));
    Some((head, body))
}
