use std::{
    fs, io,
    path::{Path, PathBuf},
};

use orbist_domain::projects::ProjectId;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::Refusal;

use crate::journal;

const SPECS: [&str; 3] = ["docs/spec.md", "docs/product.md", "SPEC.md"];
const CRITERIA: [&str; 2] = ["docs/acceptance.md", "ACCEPTANCE.md"];
const SHARED: &str = "AGENTS.md";
const OPEN: &str = "<!-- orbist:shared -->";
const CLOSE: &str = "<!-- /orbist:shared -->";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub spec: PathBuf,
    pub criteria: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum SpecError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

fn existing(folder: &Path, candidates: &[&str]) -> PathBuf {
    let found = candidates
        .iter()
        .map(|candidate| folder.join(candidate))
        .find(|path| path.is_file());
    found.unwrap_or_else(|| folder.join(candidates[0]))
}

#[must_use]
pub fn layout(folder: &Path) -> Layout {
    Layout {
        spec: existing(folder, &SPECS),
        criteria: existing(folder, &CRITERIA),
    }
}

fn maintenance_key(project: ProjectId) -> String {
    format!("maintenance/{}", project.0)
}

fn private_key(project: ProjectId) -> String {
    format!("private-instructions/{}", project.0)
}

fn save<V: serde::Serialize>(
    home: &mut Coordinator,
    key: String,
    value: &V,
) -> Result<(), SpecError> {
    Ok(home.commit_with(None, &[journal::put(key, value)?])?)
}

pub fn maintenance(home: &Coordinator, project: ProjectId) -> Result<bool, ReplicaError> {
    Ok(journal::get(home, &maintenance_key(project))?.unwrap_or(true))
}

pub fn set_maintenance(
    home: &mut Coordinator,
    project: ProjectId,
    enabled: bool,
) -> Result<(), SpecError> {
    save(home, maintenance_key(project), &enabled)
}

fn read(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        other => other,
    }
}

fn write(path: &Path, content: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)
}

pub fn record_outcome(
    home: &mut Coordinator,
    project: ProjectId,
    folder: &Path,
    note: &str,
) -> Result<Vec<PathBuf>, SpecError> {
    if !maintenance(home, project)? {
        return Ok(Vec::new());
    }
    let spec = layout(folder).spec;
    let content = format!("{}{note}\n", read(&spec)?);
    write(&spec, &content)?;
    Ok(vec![spec])
}

fn with_block(content: &str, shared: &str) -> String {
    let block = format!("{OPEN}\n{shared}\n{CLOSE}\n");
    let around = content.split_once(OPEN).and_then(|(before, rest)| {
        let (_, after) = rest.split_once(CLOSE)?;
        Some((before, after.strip_prefix('\n').unwrap_or(after)))
    });
    match around {
        Some((before, after)) => format!("{before}{block}{after}"),
        None => format!("{content}{block}"),
    }
}

pub fn save_instructions(
    home: &mut Coordinator,
    project: ProjectId,
    folder: &Path,
    shared: &str,
    private: &str,
) -> Result<(), SpecError> {
    save(home, private_key(project), &private)?;
    let file = folder.join(SHARED);
    let content = with_block(&read(&file)?, shared);
    Ok(write(&file, &content)?)
}

pub fn private_instructions(
    home: &Coordinator,
    project: ProjectId,
) -> Result<Option<String>, ReplicaError> {
    journal::get(home, &private_key(project))
}
