use gpui::{
    AnyElement, BoxShadow, Context, Hsla, IntoElement, ParentElement, Styled, canvas, div, point,
    prelude::FluentBuilder, px,
};

use super::super::Shell;
use super::super::common::mark;
use super::super::common::{icon, mono, size_of};
use super::super::draw::Brush;
use super::{
    Head, act, card, divided, field, label, link, outline, row, section, segmented, titled,
};
use crate::cues::Cue;
use crate::pages::{Intent, PageState, SettingsTab};
use crate::sources::{AUTONOMY, COST_LIMITS, DELIVERIES, ProjectChange, ProjectSettings, RIGOR};
use crate::theme;

const DELIVERY_GLYPHS: [&str; 3] = ["pr", "merge", "batch"];
const DELIVERY_NOTES: [&str; 3] = ["Opened for review", "Merged here", "Grouped by project"];

fn repositories(count: usize) -> String {
    match count {
        0 => tr!("no repository").to_owned(),
        1 => tr!("1 repository").to_owned(),
        many => tr!("{many} repositories", many = many),
    }
}

fn square(child: impl IntoElement) -> gpui::Div {
    div()
        .flex_none()
        .size(px(40.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::raised())
        .child(child)
}

fn count(value: u8, cue: Cue, color: Hsla) -> Option<gpui::Div> {
    (value > 0).then(|| {
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(mark(cue, color, 7.0))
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
        label(tr!("{name} delivers {way}", name = name, way = way)).child(icon(
            glyph,
            15.0,
            theme::quiet(),
        ))
    });
    let counts = label(tr!(
        "{name}: {a0} working, {a1} waiting",
        name = name,
        a0 = settings.working,
        a1 = settings.waiting
    ))
    .w(px(80.0))
    .flex()
    .justify_end()
    .gap(px(10.0))
    .children(count(settings.working, Cue::Solid, theme::accent()))
    .children(count(settings.waiting, Cue::Ring, theme::ember()));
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
                tr!("{name}: Open", name = name),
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
    act(tr!("Add: {title}", title = title), intent, cx)
        .justify_start()
        .w(px(374.0))
        .h(px(84.0))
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

pub(in crate::ui) const FOLDER_FORM: &str = "add folder";

fn add(shell: &Shell, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Rendering project settings only checks account availability");
    let ask = |text: &str| shell.ask_setting(text.to_owned());
    let tiles = [
        (
            "search",
            tr!("Find a repo"),
            tr!("Look through your repos"),
            ask(tr!("Find a repository of mine called ")),
        ),
        (
            "link",
            tr!("Paste a GitHub link"),
            tr!("Clone it here"),
            ask(tr!("Clone this repository: ")),
        ),
        (
            "folder",
            tr!("Folder on this computer"),
            tr!("Use what is already there"),
            Intent::Menu(FOLDER_FORM.to_owned()),
        ),
        (
            "spark",
            tr!("New project"),
            tr!("Start from nothing"),
            ask(tr!("Start a new project called ")),
        ),
        (
            "move",
            tr!("Migrate a kunchenguid/firstmate setup"),
            tr!("Bring your projects over"),
            Intent::Menu("firstmate-folder".into()),
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, tile)| choice(tile, index == 0, cx))
    .collect::<Vec<_>>();
    let key = card()
        .w(px(374.0))
        .h(px(84.0))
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
                .child(div().text_size(size_of(12.5)).child(tr!("Task key")))
                .child(field(tr!("Task key"), &shell.forms.task_key).font_family(theme::mono())),
        )
        .into_any_element();
    let open = state.menu.as_deref() == Some(FOLDER_FORM);
    let migrate = state.menu.as_deref() == Some("firstmate-folder");
    let form = card()
        .children(migrate.then(|| div().child(tr!("Add one Firstmate folder at a time. Settings and secrets stay in the original tool."))))
        .flex_row()
        .flex_wrap()
        .items_center()
        .p(px(12.0))
        .gap(px(10.0))
        .child(field(tr!("Folder to add"), &shell.new_folder).flex_1())
        .child(field(tr!("Goal of the project"), &shell.new_goal).flex_1())
        .child(outline(
            tr!("New project: Add project"),
            tr!("Add project"),
            Intent::AddProject,
            cx,
        ))
        .when_some(shell.project_error.clone(), |form, error| {
            form.child(div().w_full().child(error))
        });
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
        .children((open || migrate).then_some(form))
        .into_any_element()
}

fn workspace_section(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Builds workspace list and creation form from current settings");
    let sources = shell.sources();
    let active = sources.active_workspace();
    let mut rows: Vec<AnyElement> = sources
        .workspaces()
        .into_iter()
        .map(|workspace| {
            let current = workspace.name == active;
            let count = tr!("{a0} projects", a0 = workspace.projects);
            let mut line = row(tr!("Workspace: {a0}", a0 = workspace.name))
                .child(icon("folder", 15.0, theme::quiet()))
                .child(titled(workspace.name.clone(), count));
            if current {
                line = line.child(mono(tr!("Active").to_owned(), 11.5).text_color(theme::accent()));
            } else {
                line = line.child(outline(
                    tr!("{a0}: Switch", a0 = workspace.name),
                    tr!("Switch"),
                    Intent::WorkspaceSwitch(workspace.name),
                    cx,
                ));
            }
            line.into_any_element()
        })
        .collect();
    rows.push(
        row(tr!("New workspace"))
            .child(icon("plus", 15.0, theme::quiet()))
            .child(field(tr!("Workspace name"), &shell.forms.workspace).flex_1())
            .child(outline(
                tr!("New workspace: Create"),
                tr!("Create"),
                Intent::WorkspaceCreate,
                cx,
            ))
            .into_any_element(),
    );
    divided(rows).into_any_element()
}

pub fn list(shell: &Shell, state: &PageState, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    orbist_trace::skip!("Renders projects and workspaces settings page from current state");
    let rows: Vec<_> = shell
        .sources()
        .projects()
        .iter()
        .enumerate()
        .map(|(index, settings)| project_row(index, settings, cx))
        .collect();
    let home = shell.sources().projects_home();
    let lives = card().child(
        row(tr!("New projects go in {home}", home = home))
            .child(icon("folder", 16.0, theme::quiet()))
            .child(titled(tr!("New projects go in"), ""))
            .child(field(tr!("New projects go in"), &shell.forms.destination).flex_1())
            .child(outline(
                tr!("Save project defaults"),
                tr!("Save"),
                Intent::SaveProjectDefaults(false),
                cx,
            ))
            .child(link(
                tr!("Use default"),
                tr!("Use default"),
                Intent::SaveProjectDefaults(true),
                cx,
            )),
    );
    let mut head = Head::new(
        tr!("Projects"),
        tr!("One line each. Open a project for its settings."),
    );
    head.actions = vec![
        act(tr!("Close settings"), Intent::Close, cx)
            .gap(px(8.0))
            .px(px(14.0))
            .h(px(32.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme::accent())
            .child(icon("x", 12.0, theme::text()))
            .child(div().text_size(size_of(13.0)).child(tr!("Close")))
            .into_any_element(),
    ];
    (
        head,
        vec![
            section(tr!("Your projects"), divided(rows)),
            section(tr!("Workspaces"), workspace_section(shell, cx)),
            section(tr!("Add project"), add(shell, state, cx)),
            section(tr!("Where they live"), lives),
            super::import::view(shell, cx),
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
    orbist_trace::skip!("Builds a project detail row from values already on screen");
    row(format!("{spoken}: {value}"))
        .child(crate::ui::common::glyph(glyph, 15.0, theme::quiet()))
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

fn listed(name: &str, value: &str) -> AnyElement {
    orbist_trace::skip!("Builds one recalled entry row from text already on screen");
    row(format!("{name}: {value}"))
        .child(icon("doc", 15.0, theme::quiet()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(size_of(14.0))
                .child(name.to_owned()),
        )
        .child(mono(value.to_owned(), 12.0).text_color(theme::muted()))
        .into_any_element()
}

fn appearance_rows(index: usize, appearance: [u8; 2], cx: &mut Context<Shell>) -> [AnyElement; 2] {
    orbist_trace::skip!("Render color and icon choices for project settings");
    [
        row(tr!("Project color"))
            .child(tr!("Color"))
            .children((0..6).map(|color| {
                let pair = [color, appearance[1]];
                let (_, tint) = crate::ui::common::project_mark(pair);
                act(
                    tr!("Project color {number}", number = color + 1),
                    Intent::Appearance(index, pair),
                    cx,
                )
                .child(icon(
                    if color == appearance[0] {
                        "check-circle"
                    } else {
                        "folder"
                    },
                    18.,
                    tint,
                ))
            }))
            .into_any_element(),
        row(tr!("Center icon"))
            .child(tr!("Center icon"))
            .children((0..6).map(|glyph| {
                let pair = [appearance[0], glyph];
                let (name, tint) = crate::ui::common::project_mark(pair);
                act(
                    tr!("Center icon {name}", name = name),
                    Intent::Appearance(index, pair),
                    cx,
                )
                .child(icon(
                    name,
                    18.,
                    if glyph == appearance[1] {
                        tint
                    } else {
                        theme::quiet()
                    },
                ))
            }))
            .into_any_element(),
    ]
}

fn details(
    shell: &Shell,
    index: usize,
    settings: &ProjectSettings,
    state: &PageState,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Rendering project settings only checks account availability");
    let project = &settings.project;
    orbist_trace::skip!("Render project controls without logging private settings");
    let renaming = state.menu.as_deref() == Some("rename");
    let value = if renaming {
        vec![
            field(tr!("Project name"), &shell.forms.rename)
                .w(px(220.0))
                .into_any_element(),
            outline(
                tr!("Name: Rename"),
                tr!("Rename"),
                Intent::RenameProject(index),
                cx,
            )
            .into_any_element(),
        ]
    } else {
        vec![
            act(tr!("Name: Edit"), Intent::Menu("rename".to_owned()), cx)
                .child(mono(project.name.clone(), 12.0).text_color(theme::muted()))
                .into_any_element(),
        ]
    };
    let rename = row(tr!("Name: {a0}", a0 = project.name))
        .child(icon("user", 15.0, theme::quiet()))
        .child(div().flex_1().text_size(size_of(14.0)).child(tr!("Name")))
        .children(value)
        .into_any_element();
    let scope = link(
        tr!("Scope: Edit"),
        tr!("Edit"),
        shell.ask_setting(tr!("Change what {a0} is for: ", a0 = project.name)),
        cx,
    )
    .into_any_element();
    let [color, center_icon] = appearance_rows(index, settings.appearance, cx);
    let mut rows = vec![
        rename,
        color,
        center_icon,
        spoken_detail(
            "scope",
            tr!("Goal"),
            tr!("Scope"),
            &project.goal,
            vec![scope],
        ),
        detail("folder", tr!("Folder"), &project.folder, Vec::new()),
    ];
    if !project.repositories.is_empty() {
        rows.push(detail(
            "globe",
            tr!("Where it lives"),
            &settings.remote,
            Vec::new(),
        ));
        rows.push(detail(
            "branch",
            tr!("Working branch"),
            &settings.working_branch,
            Vec::new(),
        ));
        rows.push(detail(
            "pin",
            tr!("Default branch"),
            &settings.default_branch,
            Vec::new(),
        ));
    }
    divided(rows).into_any_element()
}

fn repository_rows(
    shell: &Shell,
    index: usize,
    settings: &ProjectSettings,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Builds repository management rows from project settings");
    let project = &settings.project;
    let multi = project.repositories.len() > 1;
    let mut rows: Vec<AnyElement> = project
        .repositories
        .iter()
        .enumerate()
        .map(|(repo_index, repository)| {
            let selected = repo_index == settings.selected_repository;
            let mut line = row(tr!(
                "Delivery target: {repository}",
                repository = repository
            ))
            .child(icon("repo", 15.0, theme::quiet()))
            .child(titled(repository.clone(), ""))
            .child(mono(project.folder.clone(), 12.0).text_color(theme::muted()));
            if multi {
                if selected {
                    line = line
                        .child(mono(tr!("Active").to_owned(), 11.5).text_color(theme::accent()));
                } else {
                    line = line.child(link(
                        tr!("{repository}: Select", repository = repository),
                        tr!("Select"),
                        Intent::SelectRepository(index, repo_index),
                        cx,
                    ));
                }
            }
            line.child(outline(
                tr!("{repository}: Move", repository = repository),
                tr!("Move"),
                Intent::MoveRepository(index, repo_index),
                cx,
            ))
            .child(outline(
                tr!("{repository}: Remove repository", repository = repository),
                tr!("Remove"),
                Intent::RemoveRepository(index, repo_index),
                cx,
            ))
            .into_any_element()
        })
        .collect();
    if !project.repositories.is_empty() {
        rows.push(
            row(tr!("Move target"))
                .child(icon("folder", 15.0, theme::quiet()))
                .child(titled(tr!("Destination folder"), ""))
                .child(field(tr!("Destination folder"), &shell.forms.move_repo).w(px(220.0)))
                .into_any_element(),
        );
    }
    rows.push(
        row(tr!("Add a repository"))
            .child(icon("plus", 15.0, theme::quiet()))
            .child(field(tr!("Repository folder"), &shell.forms.repo).w(px(220.0)))
            .child(outline(
                tr!("Add a repository: Add"),
                tr!("Add"),
                Intent::AddRepository(index),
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
    orbist_trace::skip!("Rendering project settings only checks account availability");
    let mut rows: Vec<AnyElement> = settings
        .project
        .tags
        .iter()
        .map(|tag| {
            row(tr!("Tag: {tag}", tag = tag))
                .child(icon("tag", 15.0, theme::quiet()))
                .child(titled(tag.clone(), settings.tag_note(tag).to_owned()))
                .child(link(
                    tr!("{tag}: Edit", tag = tag),
                    tr!("Edit"),
                    shell.ask_setting(tr!("Change the tag {tag}: ", tag = tag)),
                    cx,
                ))
                .into_any_element()
        })
        .collect();
    let adding = state.menu.as_deref() == Some(tr!("add tag"));
    let (spoken, intent) = if adding {
        (tr!("Add a tag: Save"), Intent::TagProject(index))
    } else {
        (
            tr!("Add a tag: Add"),
            Intent::Menu(tr!("add tag").to_owned()),
        )
    };
    rows.push(
        row(tr!("Add a tag"))
            .child(icon("plus", 15.0, theme::quiet()))
            .child(titled(tr!("Add a tag"), ""))
            .children(adding.then(|| field(tr!("New tag"), &shell.forms.tag).w(px(220.0))))
            .child(outline(spoken, tr!("Add"), intent, cx))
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
            if delivery == 2 {
                line.polyline(&[(80.0, 22.0), (115.0, 22.0), (132.0, 58.0)], false, window);
                line.disc((80.0, 22.0), 3.5, window);
                for start in [36.0, 60.0, 84.0] {
                    line.polyline(
                        &[(start, 58.0), (start + 6.0, 40.0), (80.0, 22.0)],
                        false,
                        window,
                    );
                    line.disc((start + 6.0, 40.0), 3.5, window);
                }
                return;
            }
            line.polyline(
                &[(45.0, 58.0), (60.0, 22.0), (105.0, 22.0), (120.0, 58.0)],
                false,
                window,
            );
            for spot in [(60.0, 22.0), (105.0, 22.0), (120.0, 58.0)] {
                line.disc(spot, 3.5, window);
            }
            if delivery == 1 {
                line.polyline(
                    &[(130.0, 45.0), (136.0, 51.0), (148.0, 38.0)],
                    false,
                    window,
                );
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
                let note = crate::locale::shown(note);
                let chosen = if current { tr!(", chosen") } else { "" };
                let tile = act(
                    tr!("Delivery: {name}", name = name),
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
        tr!("Rigor"),
        choices(RIGOR, |rigor| {
            Intent::Project(index, ProjectChange::Rigor(rigor))
        }),
        settings.rigor,
        cx,
    );
    let spoken = tr!(
        "Rigor, {a0} chosen",
        a0 = RIGOR.get(settings.rigor).copied().unwrap_or("")
    );
    divided([setting("shield", tr!("Rigor"), spoken, rigor)]).into_any_element()
}

fn priority_control(
    index: usize,
    settings: &ProjectSettings,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Renders the project priority selector");
    let priorities = ["Low", "Normal", "High"];
    let selected_priority = priorities
        .iter()
        .position(|name| *name == settings.priority)
        .unwrap_or(1);
    segmented(
        tr!("Priority"),
        choices(priorities, |chosen| {
            let value = priorities.get(chosen).copied().unwrap_or("Normal");
            Intent::Project(index, ProjectChange::Priority(value.to_owned()))
        }),
        selected_priority,
        cx,
    )
}

fn crew(
    shell: &Shell,
    index: usize,
    settings: &ProjectSettings,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Renders crew autonomy, instructions, spec location, and priority");
    let autonomy = segmented(
        tr!("Autonomy"),
        choices(AUTONOMY, |value| Intent::Autonomy(index, value)),
        settings.autonomy,
        cx,
    );
    let ask_before_tools = segmented(
        tr!("Ask before tools"),
        vec![
            (
                tr!("Off").to_owned(),
                Intent::Project(index, ProjectChange::AskBeforeTools(false)),
            ),
            (
                tr!("On").to_owned(),
                Intent::Project(index, ProjectChange::AskBeforeTools(true)),
            ),
        ],
        usize::from(settings.ask_before_tools),
        cx,
    );
    divided([
        setting(
            "user",
            tr!("Autonomy"),
            tr!("Setting Autonomy").to_owned(),
            autonomy,
        ),
        setting(
            "shield",
            tr!("Ask before tools"),
            tr!("Setting Ask before tools").to_owned(),
            ask_before_tools,
        ),
        detail(
            "doc",
            tr!("Instructions"),
            &settings.instructions,
            vec![
                outline(
                    tr!("Instructions: Save"),
                    tr!("Save instructions"),
                    Intent::SaveInstructions(index),
                    cx,
                )
                .into_any_element(),
            ],
        ),
        row(tr!("Shared instructions"))
            .child(icon("doc", 15.0, theme::quiet()))
            .child(titled(tr!("Shared instructions"), ""))
            .child(field(tr!("Shared instructions"), &shell.forms.shared_instructions).w(px(260.0)))
            .into_any_element(),
        row(tr!("Private instructions"))
            .child(icon("lock", 15.0, theme::quiet()))
            .child(titled(tr!("Private instructions"), ""))
            .child(
                field(
                    tr!("Private instructions"),
                    &shell.forms.private_instructions,
                )
                .w(px(260.0)),
            )
            .into_any_element(),
        detail(
            "list",
            tr!("Specification"),
            &settings.spec,
            vec![
                field(tr!("Specification path"), &shell.forms.spec_path)
                    .w(px(180.0))
                    .into_any_element(),
                outline(
                    tr!("Specification: Save"),
                    tr!("Save path"),
                    Intent::SaveSpecPath(index),
                    cx,
                )
                .into_any_element(),
                outline(
                    tr!("Specification: Check drift"),
                    tr!("Check drift"),
                    Intent::CheckDrift(index),
                    cx,
                )
                .into_any_element(),
            ],
        ),
        detail(
            "usage",
            tr!("Priority"),
            &settings.priority,
            vec![priority_control(index, settings, cx)],
        ),
    ])
    .into_any_element()
}

fn runs(
    shell: &Shell,
    index: usize,
    settings: &ProjectSettings,
    view: &orbist_protocol::fleet::View,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("runs only builds view elements from current state and changes nothing");
    let mut rows = super::fleet::placement(view, settings.id, cx);
    let manage = link(
        tr!("Accounts: Manage"),
        tr!("Manage"),
        Intent::Open(SettingsTab::Intelligence),
        cx,
    )
    .into_any_element();
    let limit = segmented(
        tr!("Cost limit"),
        choices(COST_LIMITS, |limit| {
            Intent::Project(index, ProjectChange::CostLimit(limit))
        }),
        settings.cost_limit,
        cx,
    );
    let spoken = tr!(
        "Cost limit, {a0} chosen",
        a0 = COST_LIMITS.get(settings.cost_limit).copied().unwrap_or("")
    );
    rows.extend([
        detail(
            "user",
            tr!("Accounts"),
            &tr!("{a0} accounts", a0 = settings.accounts),
            vec![manage],
        ),
        setting("coin", tr!("Cost limit"), spoken, limit),
    ]);
    if settings.cost_limit == 1 {
        rows.push(detail(
            "coin",
            tr!("Ledger units"),
            &settings
                .cap
                .map_or_else(|| tr!("Set cap to run").into(), |value| value.to_string()),
            vec![
                field(tr!("Project cap"), &shell.forms.cap)
                    .w(px(120.))
                    .into_any_element(),
                outline(
                    tr!("Save project cap"),
                    tr!("Save"),
                    Intent::SetCap(index),
                    cx,
                )
                .into_any_element(),
            ],
        ));
    }
    divided(rows).into_any_element()
}

fn removal(index: usize, name: &str, cx: &mut Context<Shell>) -> AnyElement {
    card()
        .child(
            row(tr!(
                "Remove {name}: your repositories stay where they are",
                name = name
            ))
            .child(icon("trash", 15.0, theme::lava()))
            .child(
                titled(
                    tr!("Remove {name}", name = name),
                    tr!("Your repositories stay where they are"),
                )
                .text_color(theme::lava()),
            )
            .child(
                outline(
                    tr!("{name}: Remove", name = name),
                    tr!("Remove"),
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
    orbist_trace::skip!("page only builds view elements from current state and changes nothing");
    let settings = shell.sources().projects().into_iter().nth(index)?;
    let name = settings.project.name.clone();
    let head = Head::new(
        name.clone(),
        tr!("Where its work lives and how changes leave it."),
    );
    let mut body = vec![section(
        tr!("Details"),
        details(shell, index, &settings, state, cx),
    )];
    let git = !settings.project.repositories.is_empty();
    body.push(section(
        tr!("Repositories"),
        repository_rows(shell, index, &settings, cx),
    ));
    body.push(section(
        tr!("Tags"),
        tags(shell, index, &settings, state, cx),
    ));
    if git {
        body.push(section(
            tr!("Where changes go"),
            deliveries(index, settings.delivery, cx),
        ));
        let grants = [
            ("pr", tr!("Open PR")),
            ("check", tr!("Check")),
            ("review", tr!("Independent review")),
            ("merge", tr!("Merge")),
            ("deploy", tr!("Deploy")),
        ]
        .map(|(key, name)| {
            let on = settings.grants.iter().any(|grant| grant == key);
            setting(
                "shield",
                name,
                format!("{name}, {on}"),
                super::switch(
                    name,
                    on,
                    Intent::Project(index, ProjectChange::Grant(key.into(), !on)),
                    cx,
                ),
            )
        });
        body.push(section(
            tr!("Standing grants"),
            divided(grants).into_any_element(),
        ));
        if settings.delivery == 2 || !settings.batch.is_empty() {
            let paused = settings.grants.iter().any(|a| a == "batch-paused");
            let mut rows = vec![setting(
                "batch",
                tr!("Pause batch"),
                tr!("Pause batch, {paused}", paused = paused),
                super::switch(
                    tr!("Pause batch"),
                    paused,
                    Intent::Project(index, ProjectChange::Grant("batch-paused".into(), !paused)),
                    cx,
                ),
            )];
            rows.extend(
                settings
                    .batch
                    .iter()
                    .map(|member| detail("pr", tr!("Task"), member, vec![])),
            );
            body.push(section(tr!("Batch"), divided(rows).into_any_element()));
        }
    }
    body.push(section(tr!("Rigor"), rigor(index, &settings, cx)));
    body.push(section(
        tr!("Runs on"),
        runs(shell, index, &settings, &shell.sources().fleet(), cx),
    ));
    body.push(section(
        tr!("How the crew works"),
        crew(shell, index, &settings, cx),
    ));
    let mate_id = format!("project/{}", settings.id);
    if let Some(mate) = shell.workspace.first_mate(&mate_id)
        && !mate.recalled.is_empty()
    {
        let recalled_rows: Vec<AnyElement> = mate
            .recalled
            .iter()
            .map(|entry| listed(tr!("Recalled"), entry))
            .collect();
        body.push(section(tr!("Recalled context"), divided(recalled_rows)));
    }
    body.push(section(tr!("Remove"), removal(index, &name, cx)));
    Some((head, body))
}
