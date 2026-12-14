#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{fs, path::Path, process::Command};

use orbist_engine::work::{
    RegistryError, cancel_setup, finish_setup, register, registered, removal_scope, remove_project,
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
fn recover_setup_removal() {
    let path = scratch("registry");
    let folder = path.join("app");
    let repository = folder.join("api");
    init(&repository);
    let mut home = home(&path);
    let repositories = [repository.clone()];

    let first = register(&mut home, &folder, &repositories).unwrap();
    cancel_setup(&mut home, first).unwrap();
    assert_eq!(registered(&home).unwrap(), []);
    assert!(repository.join(".git").is_dir());

    let retried = register(&mut home, &folder, &repositories).unwrap();
    assert_eq!(
        register(&mut home, &folder, &repositories).unwrap(),
        retried
    );
    assert_eq!(registered(&home).unwrap(), [retried]);
    finish_setup(&mut home, retried).unwrap();
    assert!(matches!(
        cancel_setup(&mut home, retried),
        Err(RegistryError::AlreadySetUp)
    ));

    let clean = removal_scope(&home, retried).unwrap();
    assert_eq!(clean.folder, folder);
    assert_eq!(clean.repositories, repositories);
    assert_eq!(clean.uncommitted, Vec::<String>::new());
    fs::write(repository.join("draft.txt"), "unsaved").unwrap();
    assert!(matches!(
        remove_project(&mut home, retried, &clean),
        Err(RegistryError::ScopeChanged)
    ));
    let dirty = removal_scope(&home, retried).unwrap();
    assert_eq!(dirty.uncommitted, ["api/draft.txt"]);
    remove_project(&mut home, retried, &dirty).unwrap();
    assert_eq!(registered(&home).unwrap(), []);
    assert_eq!(
        fs::read_to_string(repository.join("draft.txt")).unwrap(),
        "unsaved"
    );
}
