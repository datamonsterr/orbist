use std::path::PathBuf;

use orbist_domain::{
    projects::{GitSelection, NavigationTarget, ProjectId},
    tasks::TaskId,
};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::NodeKey;
use serde::{Deserialize, Serialize};

use crate::{journal, work};

const EXTRAS: &str = "desktop/project/";

fn default_priority() -> String {
    orbist_trace::skip!("Pure serde default for legacy project settings");
    "Normal".to_owned()
}

fn default_workspace() -> String {
    orbist_trace::skip!("Pure serde default for legacy project registrations");
    "default".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub name: String,
    pub goal: String,
    pub tags: Vec<String>,
    pub delivery: usize,
    pub autonomy: usize,
    pub rigor: usize,
    pub cost_limit: usize,
    #[serde(default = "default_priority")]
    pub priority: String,
    #[serde(default)]
    pub spec_path: String,
    #[serde(default)]
    pub ask_before_tools: bool,
    #[serde(default)]
    pub appearance: Option<[u8; 2]>,
    #[serde(default)]
    pub cap: Option<u64>,
    #[serde(default)]
    pub grants: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: ProjectId,
    pub folder: PathBuf,
    pub repositories: Vec<PathBuf>,
    pub selected_repository: Option<usize>,
    pub workspace: String,
    pub summary: String,
    pub settings: Settings,
}

#[derive(Deserialize)]
struct Registered {
    id: u64,
    folder: PathBuf,
    #[serde(default)]
    repositories: Vec<PathBuf>,
    #[serde(default)]
    selection: GitSelection,
    #[serde(default = "default_workspace")]
    workspace: String,
}

#[derive(Deserialize)]
struct Summarized {
    summary: Option<String>,
}

fn extras_key(id: u64) -> String {
    format!("{EXTRAS}{id:020}")
}

pub fn all_projects(home: &Coordinator) -> Result<Vec<Project>, ReplicaError> {
    orbist_trace::skip!("Read-only listing of all registered projects across workspaces");
    journal::list::<Registered>(home, "registration/")?
        .into_iter()
        .map(|registered| {
            let summary =
                journal::get::<Summarized>(home, &format!("project/{:020}", registered.id))?
                    .and_then(|project| project.summary)
                    .unwrap_or_default();
            let saved = journal::get(home, &extras_key(registered.id))?;
            let mut settings = saved.unwrap_or_else(|| Settings {
                name: registered.folder.file_name().map_or_else(
                    || registered.folder.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                ),
                goal: summary.clone(),
                tags: Vec::new(),
                delivery: 0,
                autonomy: 1,
                rigor: 1,
                cost_limit: 0,
                priority: default_priority(),
                spec_path: String::new(),
                ask_before_tools: false,
                appearance: None,
                cap: None,
                grants: Vec::new(),
            });
            let [first, second, ..] = registered.id.to_le_bytes();
            settings
                .appearance
                .get_or_insert([first % 6, (first ^ second) % 6]);
            let selected_repository = registered
                .selection
                .repository()
                .and_then(|repo| usize::try_from(repo.0).ok())
                .filter(|index| *index < registered.repositories.len());
            Ok(Project {
                id: ProjectId(registered.id),
                folder: registered.folder,
                repositories: registered.repositories,
                selected_repository,
                workspace: registered.workspace,
                summary,
                settings,
            })
        })
        .collect()
}

pub fn projects(home: &Coordinator) -> Result<Vec<Project>, ReplicaError> {
    orbist_trace::skip!("Read-only listing of projects in the active workspace");
    let active = work::active_workspace(home)?;
    Ok(all_projects(home)?
        .into_iter()
        .filter(|project| project.workspace == active)
        .collect())
}

pub fn save_project(
    home: &mut Coordinator,
    id: ProjectId,
    settings: &Settings,
) -> Result<(), ReplicaError> {
    let change = journal::put(extras_key(id.0), settings)?;
    home.commit_with(None, &[change])
        .map_err(|_| ReplicaError::Unreplicated)
}

#[derive(Debug, thiserror::Error)]
pub enum AssignError {
    #[error("the project has no such task")]
    UnknownTask,
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[derive(Deserialize)]
struct Queued {
    id: TaskId,
    input: String,
}

pub fn assign(
    home: &mut Coordinator,
    principal: &str,
    project: ProjectId,
    task: &TaskId,
    worker: &NodeKey,
) -> Result<work::Dispatched, AssignError> {
    let target = NavigationTarget::Project(project);
    if !work::tasks(home, target)?
        .iter()
        .any(|known| known.id == *task)
    {
        return Err(AssignError::UnknownTask);
    }
    let dispatch = work::Dispatch {
        principal,
        project,
        task: task.clone(),
        worker,
    };
    let outcome = work::dispatch_task(home, &dispatch)?;
    let repeated: Vec<_> = journal::entries::<Queued>(home, "task/")?
        .into_iter()
        .filter(|(_, queued)| queued.id == *task && queued.input.is_empty())
        .map(|(key, _)| journal::delete(key))
        .collect();
    home.commit_with(None, &repeated)
        .map_err(|_| ReplicaError::Unreplicated)?;
    Ok(outcome)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Destination {
    Home,
    Board,
    Settings,
    Folder,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Navigation {
    pub nonce: u64,
    pub target: NavigationTarget,
    pub destination: Destination,
    pub name: Option<String>,
}

pub fn navigate(home: &mut Coordinator, request: &Navigation) -> Result<(), ReplicaError> {
    orbist_trace::event!("desktop.navigation_requested");
    super::records::commit(home, &[journal::put("desktop/navigation".into(), request)?])
}

pub fn navigation(home: &Coordinator) -> Result<Option<Navigation>, ReplicaError> {
    orbist_trace::skip!("Read last requested desktop route on refresh");
    journal::get(home, "desktop/navigation")
}

pub fn publish_summary(
    home: &mut Coordinator,
    card: &orbist_protocol::CardView,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("project.summary_published", "task": card.task);
    super::records::commit(
        home,
        &[journal::put(format!("desktop/summary/{}", card.id), card)?],
    )
}

pub fn summaries(home: &Coordinator) -> Result<Vec<orbist_protocol::CardView>, ReplicaError> {
    orbist_trace::skip!("Read summary cards for the desktop feed");
    journal::list(home, "desktop/summary/")
}

impl Project {
    pub fn at_limit(&self, home: &Coordinator) -> Result<bool, ReplicaError> {
        orbist_trace::skip!("Read-only priced ledger check before placement or review");
        if self.settings.cost_limit != 1 {
            return Ok(false);
        }
        let Some(cap) = self.settings.cap else {
            return Ok(true);
        };
        let tasks: std::collections::HashSet<_> =
            work::tasks(home, NavigationTarget::Project(self.id))?
                .into_iter()
                .map(|task| task.id.0)
                .collect();
        let total = super::spends(home)?
            .into_iter()
            .filter(|s| {
                s.charge
                    .split_once('/')
                    .is_some_and(|(task, _)| tasks.contains(task))
            })
            .filter_map(|s| s.money)
            .fold(0u64, u64::saturating_add);
        Ok(total >= cap)
    }
}
