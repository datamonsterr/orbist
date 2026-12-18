use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RepositoryId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NavigationTarget {
    Global,
    Project(ProjectId),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConversationId(pub String);

impl NavigationTarget {
    #[must_use]
    pub fn conversation(self) -> ConversationId {
        ConversationId(match self {
            Self::Global => "global".to_owned(),
            Self::Project(project) => format!("project/{}", project.0),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotificationTarget(pub NavigationTarget);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRepository {
    pub id: RepositoryId,
    pub folder: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub id: ProjectId,
    pub folder: PathBuf,
    pub repositories: Vec<GitRepository>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigationError {
    DuplicateProject(ProjectId),
    DuplicateRepository {
        project: ProjectId,
        repository: RepositoryId,
    },
    UnknownProject(ProjectId),
    InvalidMruPosition(usize),
    UnknownRepository {
        project: ProjectId,
        repository: RepositoryId,
    },
}

#[derive(Debug)]
pub struct ProjectNavigation {
    projects: HashMap<ProjectId, Project>,
    most_recent_first: Vec<NavigationTarget>,
    active: NavigationTarget,
}

impl Default for ProjectNavigation {
    fn default() -> Self {
        Self::new()
    }
}

impl ProjectNavigation {
    #[must_use]
    pub fn new() -> Self {
        Self {
            projects: HashMap::new(),
            most_recent_first: vec![NavigationTarget::Global],
            active: NavigationTarget::Global,
        }
    }

    #[allow(clippy::missing_errors_doc)]
    pub fn add_project(
        &mut self,
        id: ProjectId,
        folder: impl Into<PathBuf>,
        repositories: Vec<GitRepository>,
    ) -> Result<(), NavigationError> {
        if self.projects.contains_key(&id) {
            return Err(NavigationError::DuplicateProject(id));
        }
        let mut repository_ids = HashSet::with_capacity(repositories.len());
        for repository in &repositories {
            if !repository_ids.insert(repository.id) {
                return Err(NavigationError::DuplicateRepository {
                    project: id,
                    repository: repository.id,
                });
            }
        }
        self.projects.insert(
            id,
            Project {
                id,
                folder: folder.into(),
                repositories,
            },
        );
        self.most_recent_first.push(NavigationTarget::Project(id));
        Ok(())
    }

    #[allow(clippy::missing_errors_doc)]
    pub fn project(&self, id: ProjectId) -> Result<&Project, NavigationError> {
        self.projects
            .get(&id)
            .ok_or(NavigationError::UnknownProject(id))
    }

    #[must_use]
    pub fn active(&self) -> NavigationTarget {
        self.active
    }

    #[must_use]
    pub fn pinned_tab(&self) -> NavigationTarget {
        NavigationTarget::Global
    }

    #[must_use]
    pub fn mru(&self) -> &[NavigationTarget] {
        &self.most_recent_first
    }

    #[allow(clippy::missing_errors_doc)]
    pub fn switch_to(&mut self, target: NavigationTarget) -> Result<(), NavigationError> {
        self.validate_target(target)?;
        self.activate(target);
        Ok(())
    }

    #[allow(clippy::missing_errors_doc)]
    pub fn switch_to_mru(&mut self, rank: usize) -> Result<(), NavigationError> {
        let target = *self
            .most_recent_first
            .get(rank)
            .ok_or(NavigationError::InvalidMruPosition(rank))?;
        self.activate(target);
        Ok(())
    }

    #[allow(clippy::missing_errors_doc)]
    pub fn notification_target(
        &self,
        target: NotificationTarget,
    ) -> Result<NavigationTarget, NavigationError> {
        self.validate_target(target.0)?;
        Ok(target.0)
    }

    #[allow(clippy::missing_errors_doc)]
    pub fn git_enabled(&self, project: ProjectId) -> Result<bool, NavigationError> {
        Ok(!self.project(project)?.repositories.is_empty())
    }

    #[allow(clippy::missing_errors_doc)]
    pub fn repository_folder(
        &self,
        project: ProjectId,
        repository: RepositoryId,
    ) -> Result<&Path, NavigationError> {
        let project_data = self.project(project)?;
        project_data
            .repositories
            .iter()
            .find(|repo| repo.id == repository)
            .map(|repo| repo.folder.as_path())
            .ok_or(NavigationError::UnknownRepository {
                project,
                repository,
            })
    }

    fn validate_target(&self, target: NavigationTarget) -> Result<(), NavigationError> {
        if let NavigationTarget::Project(id) = target {
            self.project(id)?;
        }
        Ok(())
    }

    fn activate(&mut self, target: NavigationTarget) {
        self.active = target;
        self.most_recent_first.retain(|entry| *entry != target);
        self.most_recent_first.insert(0, target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_contexts_are_independent_and_switch_in_mru_order() {
        let mut navigation = ProjectNavigation::new();
        let first = ProjectId(10);
        let second = ProjectId(20);
        navigation
            .add_project(first, "/work/first", Vec::new())
            .unwrap();
        navigation
            .add_project(second, "/work/second", Vec::new())
            .unwrap();

        navigation
            .switch_to(NavigationTarget::Project(first))
            .unwrap();
        navigation
            .switch_to(NavigationTarget::Project(second))
            .unwrap();

        assert_eq!(navigation.active(), NavigationTarget::Project(second));
        assert_eq!(navigation.pinned_tab(), NavigationTarget::Global);
        assert_eq!(
            navigation
                .notification_target(NotificationTarget(NavigationTarget::Global))
                .unwrap(),
            NavigationTarget::Global
        );
        assert_eq!(
            navigation.mru(),
            &[
                NavigationTarget::Project(second),
                NavigationTarget::Project(first),
                NavigationTarget::Global,
            ]
        );
        navigation.switch_to_mru(1).unwrap();
        assert_eq!(navigation.active(), NavigationTarget::Project(first));
        assert_eq!(
            navigation.project(first).unwrap().folder,
            Path::new("/work/first")
        );
        assert_eq!(
            navigation.project(second).unwrap().folder,
            Path::new("/work/second")
        );
    }

    #[test]
    fn repo_free_folder_disables_git_and_invalid_targets_are_typed() {
        let mut navigation = ProjectNavigation::new();
        let repo_free = ProjectId(7);
        navigation
            .add_project(repo_free, "/work/plain-folder", Vec::new())
            .unwrap();

        assert!(!navigation.git_enabled(repo_free).unwrap());
        assert_eq!(
            navigation.repository_folder(repo_free, RepositoryId(1)),
            Err(NavigationError::UnknownRepository {
                project: repo_free,
                repository: RepositoryId(1),
            })
        );
        assert_eq!(
            navigation
                .notification_target(NotificationTarget(NavigationTarget::Project(ProjectId(99)))),
            Err(NavigationError::UnknownProject(ProjectId(99)))
        );
        assert_eq!(
            navigation.switch_to(NavigationTarget::Project(ProjectId(99))),
            Err(NavigationError::UnknownProject(ProjectId(99)))
        );
    }

    #[test]
    fn repository_target_is_explicit_in_multi_repo_project() {
        let mut navigation = ProjectNavigation::new();
        let project = ProjectId(3);
        let selected = RepositoryId(12);
        navigation
            .add_project(
                project,
                "/work/monorepos",
                vec![
                    GitRepository {
                        id: RepositoryId(11),
                        folder: PathBuf::from("/work/monorepos/one"),
                    },
                    GitRepository {
                        id: selected,
                        folder: PathBuf::from("/work/monorepos/two"),
                    },
                ],
            )
            .unwrap();

        assert!(navigation.git_enabled(project).unwrap());
        assert_eq!(
            navigation.repository_folder(project, selected).unwrap(),
            Path::new("/work/monorepos/two")
        );
    }

    #[test]
    fn duplicate_repository_id_rejects_project_without_changing_mru() {
        let mut navigation = ProjectNavigation::new();
        let existing = ProjectId(1);
        let rejected = ProjectId(2);
        navigation
            .add_project(existing, "/work/existing", Vec::new())
            .unwrap();
        navigation
            .switch_to(NavigationTarget::Project(existing))
            .unwrap();
        let mru_before = navigation.mru().to_vec();

        let duplicate = RepositoryId(8);
        assert_eq!(
            navigation.add_project(
                rejected,
                "/work/rejected",
                vec![
                    GitRepository {
                        id: duplicate,
                        folder: PathBuf::from("/work/rejected/one"),
                    },
                    GitRepository {
                        id: duplicate,
                        folder: PathBuf::from("/work/rejected/two"),
                    },
                ],
            ),
            Err(NavigationError::DuplicateRepository {
                project: rejected,
                repository: duplicate,
            })
        );
        assert_eq!(navigation.mru(), mru_before);
        assert_eq!(
            navigation.project(rejected),
            Err(NavigationError::UnknownProject(rejected))
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitTarget {
    pub project: ProjectId,
    pub repository: u64,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitSelection {
    repository: Option<u64>,
    revision: u64,
}

impl GitSelection {
    #[must_use]
    pub fn select(self, repository: RepositoryId) -> Self {
        orbist_trace::skip!("Pure selection state transition; registry records the change");
        Self {
            repository: Some(repository.0),
            revision: self.revision + 1,
        }
    }

    #[must_use]
    pub fn clear(self) -> Self {
        orbist_trace::skip!("Pure selection reset; registry records the change");
        Self {
            repository: None,
            revision: self.revision + 1,
        }
    }

    #[must_use]
    pub fn repository(self) -> Option<RepositoryId> {
        orbist_trace::skip!("Pure read of selected repository");
        self.repository.map(RepositoryId)
    }

    #[must_use]
    pub fn target(self, project: ProjectId) -> Option<GitTarget> {
        self.repository.map(|repository| GitTarget {
            project,
            repository,
            revision: self.revision,
        })
    }
}
