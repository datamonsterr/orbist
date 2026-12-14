#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{fs, path::Path, process::Command};

use orbist_domain::tasks::TaskId;
use orbist_engine::work::{
    DeliveryError, RegistryError, Waiting, cancel_setup, finish_setup, grant, mergeable,
    propose_head, record_review, record_verification, register, registered, removal_scope,
    remove_project, request_review, revoke_grants,
};
use orbist_fleet::Coordinator;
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

fn verified(home: &mut Coordinator, task: &TaskId, revision: &str) {
    propose_head(home, task, "author", revision).unwrap();
    record_verification(home, task, revision, true).unwrap();
}

#[test]
fn enforce_review_override() {
    let path = scratch("review");
    let mut home = home(&path);
    let task = TaskId("app".to_owned());
    grant(&mut home, "app", "merge").unwrap();
    verified(&mut home, &task, "v1");
    assert_eq!(mergeable(&home, &task).unwrap(), "v1");

    request_review(&mut home, &task).unwrap();
    assert_eq!(held(&home, &task), Waiting::Review);
    assert_eq!(
        record_review(&mut home, &task, "author", "v1", true),
        Err(DeliveryError::OwnReview)
    );
    assert_eq!(held(&home, &task), Waiting::Review);

    record_review(&mut home, &task, "reviewer", "v1", false).unwrap();
    assert_eq!(held(&home, &task), Waiting::Review);
    record_review(&mut home, &task, "reviewer", "v1", true).unwrap();
    assert_eq!(mergeable(&home, &task).unwrap(), "v1");

    revoke_grants(&mut home, "app").unwrap();
    assert_eq!(held(&home, &task), Waiting::Grant);
}

#[test]
fn invalidate_review_on_push() {
    let path = scratch("push");
    let mut home = home(&path);
    let task = TaskId("app".to_owned());
    grant(&mut home, "app", "merge").unwrap();
    assert_eq!(held(&home, &task), Waiting::Head);
    request_review(&mut home, &task).unwrap();
    verified(&mut home, &task, "v1");
    record_review(&mut home, &task, "reviewer", "v1", true).unwrap();

    propose_head(&mut home, &task, "author", "v2").unwrap();
    assert_eq!(held(&home, &task), Waiting::Check);
    record_verification(&mut home, &task, "v1", true).unwrap();
    assert_eq!(held(&home, &task), Waiting::Check);
    record_verification(&mut home, &task, "v2", true).unwrap();
    assert_eq!(held(&home, &task), Waiting::Review);
    record_review(&mut home, &task, "reviewer", "v1", true).unwrap();
    assert_eq!(held(&home, &task), Waiting::Review);
    record_review(&mut home, &task, "reviewer", "v2", true).unwrap();
    assert_eq!(mergeable(&home, &task).unwrap(), "v2");
}

fn held(home: &Coordinator, task: &TaskId) -> Waiting {
    match mergeable(home, task) {
        Err(DeliveryError::Waiting(waiting)) => waiting,
        other => panic!("{other:?}"),
    }
}
