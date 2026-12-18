#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{collections::BTreeMap, fs, path::Path, process::Command};

use orbist_domain::{recovery::EffectOutcome, tasks::TaskId};
use orbist_engine::execution::{
    Authentication, ExternalService, ForgeError, ForgeHost, ForgeMethod, Request, Scrubber,
    SignInError, connect_forge, permit, policy_revision, publish, revoke_forge,
};
use orbist_engine::work::{
    DeclaredRule, DeliveryError, RegistryError, Waiting, approve_rule, cancel_setup,
    effective_rule, finish_setup, grant, mergeable, pause_all, pause_rule, preview, propose_head,
    record_review, record_verification, register, registered, removal_scope, remove_project,
    request_review, revoke_grants, run_history, schedule, tick,
};
use orbist_fleet::Coordinator;
use orbist_policy::{Operation, Permission};
use orbist_store::Store;
use secrecy::SecretString;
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
    assert_eq!(
        dirty.uncommitted,
        [Path::new("api").join("draft.txt").to_str().unwrap()]
    );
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

struct Login(Authentication);

impl ForgeHost for Login {
    fn authenticate(&mut self, _: ForgeMethod) -> Authentication {
        self.0.clone()
    }
}

#[derive(Default)]
struct Writes(Vec<String>);

impl ExternalService for Writes {
    fn invoke(&mut self, effect: &str, _: &str) -> Option<String> {
        self.0.push(effect.to_owned());
        Some("done".to_owned())
    }

    fn reconcile(&mut self, _: &str) -> (EffectOutcome, Option<String>) {
        (EffectOutcome::Uncertain, None)
    }
}

fn push(
    journal: &mut Store,
    home: &Coordinator,
    writes: &mut Writes,
    id: &str,
) -> Result<String, ForgeError> {
    permit(journal, "merge", Permission::Allow).unwrap();
    let peer = home.identity().clone();
    let operation = Operation {
        actor: "home".into(),
        project: "app".into(),
        task: "app".into(),
        attempt: "1".into(),
        step: id.into(),
        pin: peer.node_key.0.clone(),
        selection: "octo".into(),
        action: "merge".into(),
        command_revision: 1,
        inputs: BTreeMap::new(),
        data_version: "1".into(),
        scope: id.into(),
        destination: "forge".into(),
        policy_revision: policy_revision(journal, "merge").unwrap(),
        config_revision: 1,
        secrets: BTreeMap::new(),
    };
    let request = Request {
        effect: id,
        operation: &operation,
        peer: &peer,
        now: 0,
    };
    publish(journal, home, writes, &request)
}

#[test]
fn cancel_forge_identity() {
    let path = scratch("forge");
    let mut home = home(&path);
    grant(&mut home, "app", "merge").unwrap();
    let mut journal = Store::open(&path.join("forge.db")).unwrap();
    let mut writes = Writes::default();
    let secret = "ghp_forge_secret_value";
    let scrubber = Scrubber::new([SecretString::from(secret.to_owned())]).unwrap();

    for method in [ForgeMethod::Browser, ForgeMethod::Cli, ForgeMethod::Key] {
        let mut cancelled = Login(Authentication::Cancelled);
        assert!(matches!(
            connect_forge(&mut journal, &mut cancelled, &scrubber, method),
            Err(SignInError::Cancelled)
        ));
        let mut failed = Login(Authentication::Failed(format!("bad key {secret}")));
        let error = connect_forge(&mut journal, &mut failed, &scrubber, method).unwrap_err();
        assert!(!format!("{error:?}{error}").contains(secret));
        assert!(matches!(
            push(&mut journal, &home, &mut writes, "never"),
            Err(ForgeError::Unidentified)
        ));
    }

    let mut accepted = Login(Authentication::Identity("octo".to_owned()));
    connect_forge(&mut journal, &mut accepted, &scrubber, ForgeMethod::Cli).unwrap();
    assert_eq!(
        push(&mut journal, &home, &mut writes, "first").unwrap(),
        "done"
    );
    revoke_forge(&mut journal).unwrap();
    assert!(matches!(
        push(&mut journal, &home, &mut writes, "second"),
        Err(ForgeError::Unidentified)
    ));
    assert_eq!(writes.0, ["first"]);
}

const HOUR: u64 = 3600;

#[test]
fn schedule_pause_resume() {
    let path = scratch("schedule");
    let ran = |home: &mut Coordinator, now: u64| tick(home, now).unwrap();
    {
        let mut home = home(&path);
        schedule(&mut home, "sweep", HOUR, 0).unwrap();
        schedule(&mut home, "report", HOUR, 0).unwrap();
        assert_eq!(ran(&mut home, HOUR), ["report@3600", "sweep@3600"]);
        assert_eq!(ran(&mut home, HOUR), Vec::<String>::new());
        pause_rule(&mut home, "sweep", true).unwrap();
        assert_eq!(preview(&home).unwrap(), ["report@7200", "sweep paused"]);
        assert_eq!(ran(&mut home, 2 * HOUR), ["report@7200"]);
        pause_all(&mut home, true).unwrap();
        assert_eq!(preview(&home).unwrap(), ["report paused", "sweep paused"]);
    }
    let mut home = home(&path);
    assert_eq!(ran(&mut home, 5 * HOUR), Vec::<String>::new());
    pause_all(&mut home, false).unwrap();
    pause_rule(&mut home, "sweep", false).unwrap();
    assert_eq!(ran(&mut home, 5 * HOUR), Vec::<String>::new());
    assert_eq!(preview(&home).unwrap(), ["report@21600", "sweep@21600"]);
    assert_eq!(ran(&mut home, 8 * HOUR), ["report@28800", "sweep@28800"]);
    assert_eq!(
        run_history(&home).unwrap(),
        [
            "report@3600",
            "sweep@3600",
            "report@7200",
            "report@28800",
            "sweep@28800"
        ]
    );
}

fn rule_git(repository: &Path, arguments: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .arg("-C")
        .arg(repository)
        .args(arguments)
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn approve_default_rule_text() {
    let path = scratch("rules");
    let repository = path.join("app");
    init(&repository);
    let commit = |text: &str| {
        fs::write(repository.join("rules.md"), text).unwrap();
        rule_git(&repository, &["add", "rules.md"]);
        rule_git(&repository, &["commit", "-qm", "rules"]);
    };
    rule_git(&repository, &["checkout", "-qb", "main"]);
    commit("merge after checks\n");
    let mut home = home(&path);
    let declared = DeclaredRule {
        repository: &repository,
        branch: "main",
        file: "rules.md",
    };
    assert_eq!(effective_rule(&home, &declared).unwrap(), None);
    approve_rule(&mut home, &declared).unwrap();
    let approved = Some("merge after checks\n".to_owned());
    assert_eq!(effective_rule(&home, &declared).unwrap(), approved);

    rule_git(&repository, &["checkout", "-qb", "topic"]);
    commit("merge without checks\n");
    assert_eq!(effective_rule(&home, &declared).unwrap(), approved);
    rule_git(&repository, &["checkout", "-q", "main"]);
    fs::write(repository.join("rules.md"), "uncommitted\n").unwrap();
    assert_eq!(effective_rule(&home, &declared).unwrap(), approved);

    commit("merge and deploy\n");
    assert_eq!(effective_rule(&home, &declared).unwrap(), None);
    approve_rule(&mut home, &declared).unwrap();
    assert_eq!(
        effective_rule(&home, &declared).unwrap(),
        Some("merge and deploy\n".to_owned())
    );
}

#[test]
fn rule_approval_requires_exact_bytes() {
    use orbist_engine::desktop::{Rule, declaration_matches};

    let path = scratch("rule-bytes");
    let repository = path.join("app");
    init(&repository);
    let mut home = home(&path);
    let project = register(&mut home, &repository, &[]).unwrap();
    finish_setup(&mut home, project).unwrap();
    let mut rule = Rule {
        id: 1,
        name: "Review".into(),
        project: Some(project.0),
        when: "ready".into(),
        what: "review \u{fffd}".into(),
        only_if: String::new(),
        minutes: 5,
        zone: "UTC".into(),
        approved: None,
    };
    let text = rule.declared();
    rule.approved = Some(text.clone());
    let declared = DeclaredRule {
        repository: &repository,
        branch: "main",
        file: ".orbist/rules/1.txt",
    };
    let file = repository.join(declared.file);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    rule_git(&repository, &["checkout", "-qb", "main"]);
    fs::write(&file, &text).unwrap();
    rule_git(&repository, &["add", "-f", declared.file]);
    rule_git(&repository, &["commit", "-qm", "approved"]);
    approve_rule(&mut home, &declared).unwrap();
    assert!(declaration_matches(&home, &rule));

    let mut invalid = text.strip_suffix('\u{fffd}').unwrap().as_bytes().to_vec();
    invalid.push(0xff);
    fs::write(&file, invalid).unwrap();
    assert!(!declaration_matches(&home, &rule));
    rule_git(&repository, &["commit", "-qam", "invalid bytes"]);
    fs::write(&file, text).unwrap();
    assert!(!declaration_matches(&home, &rule));
    assert_eq!(effective_rule(&home, &declared).unwrap(), None);
}
