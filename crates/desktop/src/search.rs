use crate::keys::Command;
use crate::model::{CrewState, Workspace};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchEntry {
    pub title: String,
    pub detail: String,
    pub keycap: Option<String>,
    pub refused: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchGroup {
    pub title: &'static str,
    pub entries: Vec<SearchEntry>,
}

fn entry(title: &str, detail: &str) -> SearchEntry {
    SearchEntry {
        title: title.to_owned(),
        detail: detail.to_owned(),
        keycap: None,
        refused: None,
    }
}

fn commands(workspace: &dyn Workspace, active: &str) -> Vec<SearchEntry> {
    let working = workspace.first_mate(active).is_some_and(|mate| {
        mate.crew
            .iter()
            .any(|crew| crew.state == CrewState::Working)
    });
    let mut entries: Vec<_> = [Command::Cards, Command::Settings, Command::SwitchFirstMate]
        .into_iter()
        .map(|command| SearchEntry {
            keycap: Some(command.keycap()),
            ..entry(command.name(), "")
        })
        .collect();
    entries.push(SearchEntry {
        refused: (!working).then(|| tr!("Nothing is running").to_owned()),
        ..entry(tr!("Stop all crewmates"), "")
    });
    entries
}

#[must_use]
pub fn search(workspace: &dyn Workspace, active: &str, query: &str) -> Vec<SearchGroup> {
    orbist_trace::skip!("Read-only search over the active workspace projection");
    let cards: Vec<SearchEntry> = if active == "global" {
        workspace
            .first_mates()
            .iter()
            .flat_map(|mate| workspace.cards(&mate.id))
            .map(|crew| entry(&crew.title, &crew.key))
            .collect()
    } else {
        workspace
            .cards(active)
            .into_iter()
            .map(|crew| entry(&crew.title, &crew.key))
            .collect()
    };
    let shown = if query.trim().is_empty() {
        2
    } else {
        usize::MAX
    };
    let settings = [
        tr!("Start at login"),
        tr!("Notify me when my first mate needs me"),
        tr!("Show in dock"),
        tr!("Keep a closed task's working files"),
        tr!("How long to keep working files"),
        tr!("Claude crewmates"),
        tr!("Set by your organization"),
        tr!("Dictation"),
        tr!("Release channel"),
        tr!("Install updates automatically"),
        tr!("Check for updates"),
        tr!("Purge task data"),
        tr!("Delete all local data"),
        tr!("Reset this computer"),
        tr!("Remove the app"),
    ]
    .into_iter()
    .map(|title| entry(title, "General"))
    .take(shown)
    .collect();
    let tasks: Vec<SearchEntry> = if active == "global" {
        workspace
            .first_mates()
            .iter()
            .flat_map(|mate| mate.crew.iter())
            .map(|crew| entry(&crew.title, &crew.key))
            .collect()
    } else {
        workspace.first_mate(active).map_or_else(Vec::new, |mate| {
            mate.crew
                .iter()
                .map(|crew| entry(&crew.title, &crew.key))
                .collect()
        })
    };
    let query = query.trim().to_lowercase();
    [
        ("Commands", commands(workspace, active)),
        ("Cards", cards),
        ("Settings", settings),
        ("Tasks", tasks),
    ]
    .into_iter()
    .map(|(title, mut entries): (_, Vec<SearchEntry>)| {
        entries.retain(|item| {
            item.title.to_lowercase().contains(&query)
                || item.detail.to_lowercase().contains(&query)
        });
        SearchGroup { title, entries }
    })
    .filter(|group| !group.entries.is_empty())
    .collect()
}
