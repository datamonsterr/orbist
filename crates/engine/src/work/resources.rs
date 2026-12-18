use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, ReplicaError};
use serde::{Deserialize, Serialize};

use super::MemoryError;
use crate::journal;

pub const ORBIST_CONFIG: &str = include_str!("orbist-config.md");

pub fn skill_bank(
    home: &Coordinator,
    data: &Path,
    account: &str,
    target: orbist_domain::projects::NavigationTarget,
) -> Result<Vec<Skill>, ReplicaError> {
    use orbist_domain::projects::NavigationTarget;
    use orbist_system1::Scope;
    orbist_trace::skip!("Skill inventory contains private project and account metadata");
    let mut offered = vec![Skill {
        name: "orbist-config".into(),
        source: Source::BuiltIn,
    }];
    let machine = home.identity().device_name.clone();
    let scope = match target {
        NavigationTarget::Global => Scope::Computer { machine },
        NavigationTarget::Project(id) => {
            if let Some(project) = crate::desktop::all_projects(home)?
                .into_iter()
                .find(|p| p.id == id)
            {
                discover(&mut offered, &project.folder, &Source::Project);
            }
            Scope::Project {
                machine,
                project: id.0.to_string(),
            }
        }
    };
    if let Some(folder) = std::env::home_dir() {
        discover(&mut offered, &folder, &Source::Personal);
    }
    if let Some(bank) = crate::setup::inherited::bank(data, account)
        .or_else(|| crate::execution::system1::bank(data, &scope))
    {
        offered.extend(
            bank.skills
                .into_iter()
                .filter(|s| s.id != "orbist-config")
                .map(|s| Skill {
                    name: s.id,
                    source: Source::Plugin(s.category),
                }),
        );
    }
    Ok(resolve_skills(&offered, &BTreeSet::new()))
}

fn discover(offered: &mut Vec<Skill>, folder: &Path, source: &Source) {
    orbist_trace::skip!("Directory names are private skill metadata");
    for root in [".agents/skills", ".claude/skills", ".codex/skills"] {
        let Ok(entries) = fs::read_dir(folder.join(root)) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name != "orbist-config"
                && name.len() <= 100
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                && entry.path().join("SKILL.md").is_file()
            {
                offered.push(Skill {
                    name,
                    source: source.clone(),
                });
            }
        }
    }
}

const PERSONAL_LIMIT: usize = 256;
const HOME_INSTRUCTIONS: [&str; 3] = ["AGENTS.md", ".claude/CLAUDE.md", ".codex/AGENTS.md"];
const ENTRIES: &str = "knowledge/";
const DISABLED: &str = "collection-disabled/";
const USED: &str = "knowledge-used/";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Project,
    Personal,
    Plugin(String),
    BuiltIn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub source: Source,
}

#[must_use]
pub fn resolve_skills(offered: &[Skill], disabled_in_project: &BTreeSet<String>) -> Vec<Skill> {
    let listed: BTreeSet<&str> = offered
        .iter()
        .filter(|skill| skill.source == Source::Personal)
        .map(|skill| skill.name.as_str())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(PERSONAL_LIMIT)
        .collect();
    let mut chosen: BTreeMap<&str, &Source> = BTreeMap::new();
    for skill in offered {
        let hidden = match skill.source {
            Source::Project => disabled_in_project.contains(&skill.name),
            Source::Personal => !listed.contains(skill.name.as_str()),
            Source::Plugin(_) | Source::BuiltIn => false,
        };
        if !hidden {
            let best = chosen.entry(&skill.name).or_insert(&skill.source);
            *best = (*best).min(&skill.source);
        }
    }
    chosen
        .into_iter()
        .map(|(name, source)| Skill {
            name: name.to_owned(),
            source: source.clone(),
        })
        .collect()
}

#[must_use]
pub fn home_instructions(home_folder: &Path) -> Option<PathBuf> {
    HOME_INSTRUCTIONS
        .iter()
        .map(|file| home_folder.join(file))
        .find(|path| fs::read_to_string(path).is_ok())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Finding,
    Reference,
    Direction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub collection: String,
    pub kind: Kind,
    pub text: String,
    pub source: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recalled {
    pub entry: Entry,
    pub missing: bool,
}

fn disabled_key(collection: &str) -> String {
    format!("{DISABLED}{collection}")
}

pub fn save_entry(home: &mut Coordinator, entry: &Entry) -> Result<(), MemoryError> {
    let change = journal::put(format!("{ENTRIES}{}", entry.id), entry)?;
    home.commit_with(None, &[change])?;
    orbist_trace::event!("knowledge.saved", "collection": entry.collection);
    Ok(())
}

pub fn remove_entry(home: &mut Coordinator, id: &str) -> Result<(), MemoryError> {
    home.commit_with(None, &[journal::delete(format!("{ENTRIES}{id}"))])?;
    orbist_trace::event!("knowledge.removed", "id": id);
    Ok(())
}

pub fn enable_collection(
    home: &mut Coordinator,
    collection: &str,
    enabled: bool,
) -> Result<(), MemoryError> {
    let key = disabled_key(collection);
    let change = if enabled {
        journal::delete(key)
    } else {
        journal::put(key, &collection)?
    };
    home.commit_with(None, &[change])?;
    orbist_trace::event!("knowledge.collection_toggled", "collection": collection, "enabled": enabled);
    Ok(())
}

pub fn collections(home: &Coordinator) -> Result<Vec<(String, bool)>, ReplicaError> {
    orbist_trace::skip!("Read-only listing of knowledge collections");
    let disabled: BTreeSet<String> = journal::list(home, DISABLED)?.into_iter().collect();
    let mut names: BTreeSet<String> = disabled.iter().cloned().collect();
    for entry in journal::list::<Entry>(home, ENTRIES)? {
        names.insert(entry.collection);
    }
    Ok(names
        .into_iter()
        .map(|name| {
            let enabled = !disabled.contains(&name);
            (name, enabled)
        })
        .collect())
}

pub fn note_knowledge_used(
    home: &mut Coordinator,
    task: &TaskId,
    entry_id: &str,
) -> Result<(), MemoryError> {
    let key = format!("{USED}{}", task.0);
    let mut entries: Vec<String> = journal::get(home, &key)?.unwrap_or_default();
    if !entries.iter().any(|existing| existing == entry_id) {
        entries.push(entry_id.to_owned());
        home.commit_with(None, &[journal::put(key, &entries)?])?;
    }
    orbist_trace::event!("knowledge.used_noted", "task": task.0, "count": entries.len());
    Ok(())
}

pub fn knowledge_used(home: &Coordinator, task: &TaskId) -> Result<usize, ReplicaError> {
    orbist_trace::skip!("Read-only count of active knowledge notes used by a task");
    let used: Vec<String> = journal::get(home, &format!("{USED}{}", task.0))?.unwrap_or_default();
    if used.is_empty() {
        return Ok(0);
    }
    let active: BTreeSet<String> = recall_entries(home)?
        .into_iter()
        .map(|item| item.entry.id)
        .collect();
    Ok(used.into_iter().filter(|id| active.contains(id)).count())
}

pub fn recall_entries(home: &Coordinator) -> Result<Vec<Recalled>, ReplicaError> {
    orbist_trace::skip!("Read-only knowledge entry recall");
    let disabled: BTreeSet<String> = journal::list(home, DISABLED)?.into_iter().collect();
    Ok(journal::list::<Entry>(home, ENTRIES)?
        .into_iter()
        .filter(|entry| !disabled.contains(&entry.collection))
        .map(|entry| Recalled {
            missing: !entry.source.exists(),
            entry,
        })
        .collect())
}
