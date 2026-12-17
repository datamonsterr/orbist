use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use orbist_domain::projects::{GitSelection, GitTarget, ProjectId, RepositoryId};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{NodeKey, Refusal};
use serde::{Deserialize, Serialize};

use crate::journal;

const DEFAULT_WORKSPACE: &str = "default";
const WORKSPACES: &str = "workspace/";
const ACTIVE_WORKSPACE: &str = "active-workspace";

fn default_workspace() -> String {
    orbist_trace::skip!("Pure serde default for legacy registrations");
    DEFAULT_WORKSPACE.to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRecord {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryInfo {
    pub remote: String,
    pub working_branch: String,
    pub default_branch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Registration {
    id: u64,
    folder: PathBuf,
    repositories: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder_owner: Option<orbist_protocol::NodeKey>,
    #[serde(default = "default_workspace")]
    workspace: String,
    selection: GitSelection,
    ready: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovalScope {
    pub folder: PathBuf,
    pub repositories: Vec<PathBuf>,
    pub uncommitted: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("no such project")]
    UnknownProject,
    #[error("no repository is selected")]
    NoRepository,
    #[error("the selection changed since this action was prepared")]
    StaleTarget,
    #[error("the project is already set up")]
    AlreadySetUp,
    #[error("what would be removed changed since it was shown")]
    ScopeChanged,
    #[error("git failed: {0}")]
    Git(String),
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

const PREFIX: &str = "registration/";
const SEQUENCE: &str = "sequence/registration";

fn key(id: u64) -> String {
    format!("{PREFIX}{id:020}")
}

fn load(home: &Coordinator, id: ProjectId) -> Result<Registration, RegistryError> {
    journal::get(home, &key(id.0))?.ok_or(RegistryError::UnknownProject)
}

fn save(home: &mut Coordinator, registration: &Registration) -> Result<(), RegistryError> {
    let change = journal::put(key(registration.id), registration)?;
    Ok(home.commit_with(None, &[change])?)
}

fn all(home: &Coordinator) -> Result<Vec<Registration>, ReplicaError> {
    journal::list(home, PREFIX)
}

fn forget(home: &mut Coordinator, id: ProjectId) -> Result<(), RegistryError> {
    Ok(home.commit_with(None, &[journal::delete(key(id.0))])?)
}

fn git(directory: &Path, arguments: &[&str]) -> Result<String, RegistryError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .output()
        .map_err(|error| RegistryError::Git(error.to_string()))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(RegistryError::Git(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    }
}

pub fn workspaces(home: &Coordinator) -> Result<Vec<WorkspaceRecord>, ReplicaError> {
    orbist_trace::skip!("Read-only listing of configured workspaces");
    let mut found = vec![WorkspaceRecord {
        id: DEFAULT_WORKSPACE.to_owned(),
        name: "Default".to_owned(),
    }];
    for record in journal::list::<WorkspaceRecord>(home, WORKSPACES)? {
        if record.id != DEFAULT_WORKSPACE {
            found.push(record);
        }
    }
    Ok(found)
}

pub fn active_workspace(home: &Coordinator) -> Result<String, ReplicaError> {
    orbist_trace::skip!("Read-only lookup of the active workspace");
    Ok(journal::get::<String>(home, ACTIVE_WORKSPACE)?.unwrap_or_else(default_workspace))
}

pub fn project_workspace(home: &Coordinator, project: ProjectId) -> Result<String, ReplicaError> {
    orbist_trace::skip!("Read-only lookup of a project's workspace");
    Ok(journal::get::<Registration>(home, &key(project.0))?
        .map_or_else(default_workspace, |registration| registration.workspace))
}

pub fn create_workspace(
    home: &mut Coordinator,
    name: &str,
) -> Result<WorkspaceRecord, RegistryError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(RegistryError::Refused(Refusal::OutOfScope));
    }
    let existing = workspaces(home)?;
    if existing
        .iter()
        .any(|ws| ws.name.eq_ignore_ascii_case(trimmed))
    {
        return Err(RegistryError::Refused(Refusal::OutOfScope));
    }
    let mut slug: String = trimmed
        .chars()
        .filter_map(|c| {
            if c.is_ascii_alphanumeric() {
                Some(c.to_ascii_lowercase())
            } else if c == ' ' || c == '-' || c == '_' {
                Some('-')
            } else {
                None
            }
        })
        .collect();
    if slug.is_empty() || existing.iter().any(|ws| ws.id == slug) {
        slug = format!("ws-{}", existing.len() + 1);
    }
    let record = WorkspaceRecord {
        id: slug.clone(),
        name: trimmed.to_owned(),
    };
    let change = journal::put(format!("{WORKSPACES}{slug}"), &record)?;
    home.commit_with(None, &[change])?;
    orbist_trace::event!("workspace.created", "workspace": record.id);
    Ok(record)
}

pub fn switch_workspace(home: &mut Coordinator, workspace: &str) -> Result<(), RegistryError> {
    let valid = workspace == DEFAULT_WORKSPACE
        || journal::get::<WorkspaceRecord>(home, &format!("{WORKSPACES}{workspace}"))?.is_some();
    if !valid {
        return Err(RegistryError::Refused(Refusal::OutOfScope));
    }
    let change = journal::put(ACTIVE_WORKSPACE.to_owned(), &workspace.to_owned())?;
    home.commit_with(None, &[change])?;
    orbist_trace::event!("workspace.switched", "workspace": workspace);
    Ok(())
}

pub fn register(
    home: &mut Coordinator,
    folder: &Path,
    repositories: &[PathBuf],
) -> Result<ProjectId, RegistryError> {
    let ws = active_workspace(home)?;
    orbist_trace::event!("project.register_requested", "repositories": repositories.len(), "workspace": ws);
    if let Some(existing) = all(home)?
        .into_iter()
        .find(|known| known.folder == folder && known.workspace == ws)
    {
        return Ok(ProjectId(existing.id));
    }
    let id = journal::get::<u64>(home, SEQUENCE)?.unwrap_or_default() + 1;
    let registration = Registration {
        id,
        folder: folder.to_path_buf(),
        repositories: repositories.to_vec(),
        folder_owner: repositories
            .is_empty()
            .then(|| home.identity().node_key.clone()),
        workspace: ws,
        selection: GitSelection::default(),
        ready: false,
    };
    let changes = [
        journal::put(SEQUENCE.to_owned(), &id)?,
        journal::put(key(id), &registration)?,
    ];
    home.commit_with(None, &changes)?;
    Ok(ProjectId(id))
}

pub fn local_folder(home: &Coordinator, project: ProjectId) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only folder locality check");
    let registration: Option<Registration> = journal::get(home, &key(project.0))?;
    Ok(registration.is_some_and(|r| r.repositories.is_empty()))
}

pub(crate) fn folder_elsewhere(
    home: &Coordinator,
    project: ProjectId,
    worker: &NodeKey,
) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only folder ownership check");
    let registration: Option<Registration> = journal::get(home, &key(project.0))?;
    Ok(registration.is_some_and(|r| {
        r.repositories.is_empty()
            && r.folder_owner.as_ref().unwrap_or(&home.identity().node_key) != worker
    }))
}

pub(crate) fn owns_folder(
    home: &mut Coordinator,
    project: ProjectId,
) -> Result<bool, ReplicaError> {
    orbist_trace::event!("project.folder_ownership_checked", "project": project.0.to_string());
    let Some(mut registration) = journal::get::<Registration>(home, &key(project.0))? else {
        return Ok(false);
    };
    if !registration.repositories.is_empty() {
        return Ok(true);
    }
    let owner = &home.identity().node_key;
    if let Some(held) = registration.folder_owner.as_ref() {
        return Ok(held == owner);
    }
    if !registration.folder.is_dir() {
        return Ok(false);
    }
    registration.folder_owner = Some(owner.clone());
    let update = journal::put(key(project.0), &registration)?;
    home.commit_with(None, &[update])
        .map_err(|_| ReplicaError::Unreplicated)?;
    Ok(true)
}

pub fn registered(home: &Coordinator) -> Result<Vec<ProjectId>, ReplicaError> {
    Ok(all(home)?
        .into_iter()
        .map(|registration| ProjectId(registration.id))
        .collect())
}

pub fn finish_setup(home: &mut Coordinator, id: ProjectId) -> Result<(), RegistryError> {
    let mut registration = load(home, id)?;
    registration.ready = true;
    save(home, &registration)
}

pub fn cancel_setup(home: &mut Coordinator, id: ProjectId) -> Result<(), RegistryError> {
    if load(home, id)?.ready {
        return Err(RegistryError::AlreadySetUp);
    }
    forget(home, id)
}

pub fn removal_scope(home: &Coordinator, id: ProjectId) -> Result<RemovalScope, RegistryError> {
    let registration = load(home, id)?;
    let mut uncommitted = Vec::new();
    for repository in &registration.repositories {
        let name = repository
            .strip_prefix(&registration.folder)
            .unwrap_or(repository);
        let status = git(repository, &["status", "--porcelain", "-uall"])?;
        uncommitted.extend(
            status
                .lines()
                .filter_map(|line| line.get(3..))
                .map(|file| name.join(file).display().to_string()),
        );
    }
    Ok(RemovalScope {
        folder: registration.folder,
        repositories: registration.repositories,
        uncommitted,
    })
}

pub fn remove_project(
    home: &mut Coordinator,
    id: ProjectId,
    shown: &RemovalScope,
) -> Result<(), RegistryError> {
    if removal_scope(home, id)? != *shown {
        return Err(RegistryError::ScopeChanged);
    }
    forget(home, id)
}

pub fn add_repository(
    home: &mut Coordinator,
    id: ProjectId,
    folder: &Path,
) -> Result<(), RegistryError> {
    let canonical = folder
        .canonicalize()
        .map_err(|error| RegistryError::Git(error.to_string()))?;
    if !canonical.is_dir() || !canonical.join(".git").exists() {
        return Err(RegistryError::Git(
            "Select a Git repository folder.".to_owned(),
        ));
    }
    let mut registration = load(home, id)?;
    if !registration.repositories.contains(&canonical) {
        registration.repositories.push(canonical);
        registration.folder_owner = None;
        save(home, &registration)?;
    }
    orbist_trace::event!("project.repository_added", "project": id.0, "repositories": registration.repositories.len());
    Ok(())
}

pub fn remove_repository(
    home: &mut Coordinator,
    id: ProjectId,
    repository: RepositoryId,
) -> Result<(), RegistryError> {
    let mut registration = load(home, id)?;
    let index = usize::try_from(repository.0).map_err(|_| RegistryError::NoRepository)?;
    if index >= registration.repositories.len() {
        return Err(RegistryError::NoRepository);
    }
    registration.repositories.remove(index);
    registration.selection = registration.selection.clear();
    if registration.repositories.is_empty() {
        registration.folder_owner = Some(home.identity().node_key.clone());
    }
    save(home, &registration)?;
    orbist_trace::event!("project.repository_removed", "project": id.0, "repositories": registration.repositories.len());
    Ok(())
}

pub fn move_repository(
    home: &mut Coordinator,
    id: ProjectId,
    repository: RepositoryId,
    destination: &Path,
) -> Result<(), RegistryError> {
    let mut registration = load(home, id)?;
    let index = usize::try_from(repository.0).map_err(|_| RegistryError::NoRepository)?;
    let Some(existing) = registration.repositories.get(index).cloned() else {
        return Err(RegistryError::NoRepository);
    };
    let next = if destination.exists() {
        let canonical = destination
            .canonicalize()
            .map_err(|error| RegistryError::Git(error.to_string()))?;
        if !canonical.is_dir() || !canonical.join(".git").exists() {
            return Err(RegistryError::Git(
                "Select a Git repository destination.".to_owned(),
            ));
        }
        canonical
    } else if existing.exists() {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|error| RegistryError::Git(error.to_string()))?;
        }
        fs::rename(&existing, destination)
            .map_err(|error| RegistryError::Git(error.to_string()))?;
        destination
            .canonicalize()
            .map_err(|error| RegistryError::Git(error.to_string()))?
    } else {
        return Err(RegistryError::Git(
            "Destination repository does not exist.".to_owned(),
        ));
    };
    registration.repositories[index] = next;
    if registration.selection.repository() == Some(repository) {
        registration.selection = registration.selection.select(repository);
    }
    save(home, &registration)?;
    orbist_trace::event!("project.repository_moved", "project": id.0, "repository": repository.0);
    Ok(())
}

pub fn spec_folder(home: &Coordinator, id: ProjectId) -> Result<PathBuf, RegistryError> {
    orbist_trace::skip!("Read-only resolution of the folder holding the project spec");
    let registration = load(home, id)?;
    let chosen = registration
        .selection
        .repository()
        .and_then(|repo| usize::try_from(repo.0).ok())
        .and_then(|index| registration.repositories.get(index))
        .or_else(|| registration.repositories.first());
    Ok(chosen.cloned().unwrap_or(registration.folder))
}

pub fn repository_info(directory: &Path) -> RepositoryInfo {
    orbist_trace::skip!("Read-only Git metadata inspection without tracing paths");
    if !directory.join(".git").exists() {
        return RepositoryInfo::default();
    }
    let working_branch = git(directory, &["symbolic-ref", "--short", "HEAD"])
        .or_else(|_| git(directory, &["rev-parse", "--abbrev-ref", "HEAD"]))
        .map(|text| text.trim().to_owned())
        .unwrap_or_default();
    let default_branch = git(
        directory,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    )
    .ok()
    .map(|text| {
        let trimmed = text.trim();
        trimmed
            .strip_prefix("origin/")
            .unwrap_or(trimmed)
            .to_owned()
    })
    .filter(|branch| !branch.is_empty())
    .or_else(|| {
        ["main", "master"]
            .into_iter()
            .find(|branch| {
                git(
                    directory,
                    &[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        &format!("refs/heads/{branch}"),
                    ],
                )
                .is_ok()
            })
            .map(str::to_owned)
    })
    .unwrap_or_else(|| working_branch.clone());
    let remote = git(directory, &["remote", "get-url", "origin"])
        .or_else(|_| {
            let first = git(directory, &["remote"])?
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned();
            if first.is_empty() {
                Ok(String::new())
            } else {
                git(directory, &["remote", "get-url", &first])
            }
        })
        .map(|text| text.trim().to_owned())
        .unwrap_or_default();
    RepositoryInfo {
        remote,
        working_branch,
        default_branch,
    }
}

pub fn select_repository(
    home: &mut Coordinator,
    id: ProjectId,
    repository: RepositoryId,
) -> Result<(), RegistryError> {
    let mut registration = load(home, id)?;
    let known =
        usize::try_from(repository.0).is_ok_and(|index| index < registration.repositories.len());
    if !known {
        return Err(RegistryError::NoRepository);
    }
    registration.selection = registration.selection.select(repository);
    save(home, &registration)
}

pub fn git_target(home: &Coordinator, id: ProjectId) -> Result<GitTarget, RegistryError> {
    load(home, id)?
        .selection
        .target(id)
        .ok_or(RegistryError::NoRepository)
}

pub fn run_git(
    home: &Coordinator,
    target: GitTarget,
    arguments: &[&str],
) -> Result<String, RegistryError> {
    let registration = load(home, target.project)?;
    if registration.selection.target(target.project) != Some(target) {
        return Err(RegistryError::StaleTarget);
    }
    let repository = usize::try_from(target.repository)
        .ok()
        .and_then(|index| registration.repositories.get(index))
        .ok_or(RegistryError::NoRepository)?;
    git(repository, arguments)
}

pub fn repository_identity(directory: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    orbist_trace::skip!(
        "Pure repository identity hash from the checkout; file contents are not traced"
    );
    let invalid = || std::io::Error::other("Select a Git checkout with a complete initial commit.");
    let metadata = directory
        .join(".git")
        .symlink_metadata()
        .map_err(|_| invalid())?;
    if !(metadata.is_dir() || metadata.is_file()) {
        return Err(invalid());
    }
    let output = Command::new("git")
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--no-replace-objects",
            "rev-list",
            "--max-parents=0",
            "HEAD",
        ])
        .output()?;
    let roots = std::str::from_utf8(&output.stdout).map_err(|_| invalid())?;
    let mut ids: Vec<_> = roots.lines().collect();
    if !output.status.success()
        || ids.is_empty()
        || ids
            .iter()
            .any(|id| !matches!(id.len(), 40 | 64) || !id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(invalid());
    }
    ids.sort_unstable();
    Ok(orbist_fleet::checkpoint::hex(&Sha256::digest(
        ids.join("\n"),
    )))
}
