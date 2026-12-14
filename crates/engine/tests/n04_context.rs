#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{fs, path::Path, process::Command};

use orbist_domain::projects::RepositoryId;
use orbist_engine::work::{
    RegistryError, git_target, register, removal_scope, remove_project, run_git, select_repository,
};
use support::{home, scratch};

fn init(path: &Path) {
    fs::create_dir_all(path).unwrap();
    let status = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["init", "-q"])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn reject_wrong_repository() {
    let path = scratch("targets");
    let folder = path.join("multi");
    let repositories = [folder.join("api"), folder.join("web")];
    for repository in &repositories {
        init(repository);
    }
    let mut home = home(&path);
    let project = register(&mut home, &folder, &repositories).unwrap();

    assert!(matches!(
        git_target(&home, project),
        Err(RegistryError::NoRepository)
    ));
    select_repository(&mut home, project, RepositoryId(0)).unwrap();
    let pending = git_target(&home, project).unwrap();
    select_repository(&mut home, project, RepositoryId(1)).unwrap();
    assert!(matches!(
        run_git(&home, pending, &["checkout", "-q", "-b", "stale"]),
        Err(RegistryError::StaleTarget)
    ));
    let current = git_target(&home, project).unwrap();
    run_git(&home, current, &["checkout", "-q", "-b", "chosen"]).unwrap();
    let head = |repository: &Path| fs::read_to_string(repository.join(".git/HEAD")).unwrap();
    assert!(head(&repositories[1]).contains("chosen"));
    assert!(!head(&repositories[0]).contains("stale"));
    assert!(!head(&repositories[0]).contains("chosen"));

    let scope = removal_scope(&home, project).unwrap();
    remove_project(&mut home, project, &scope).unwrap();
    assert!(matches!(
        run_git(&home, current, &["status"]),
        Err(RegistryError::UnknownProject)
    ));
}
