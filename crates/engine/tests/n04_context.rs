#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{fs, path::Path, process::Command};

use orbist_domain::projects::{NavigationTarget, ProjectId, RepositoryId};
use orbist_engine::work::{
    Advice, Interaction, RegistryError, Sources, applicable, correct, dismiss, git_target,
    instructions, layout, maintenance, note_correction, note_failure, private_instructions,
    record_outcome, register, removal_scope, remove_project, run_git, save_instructions,
    select_repository, set_maintenance, spec_drift, suggestions,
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

fn project(folder: &str) -> ProjectId {
    ProjectId(folder.len() as u64)
}

#[test]
fn maintain_existing_spec() {
    let path = scratch("layout");
    let mut home = home(&path);
    let existing = path.join("existing");
    fs::create_dir_all(existing.join("docs")).unwrap();
    fs::write(existing.join("docs/product.md"), "# Product\n").unwrap();
    let empty = path.join("empty");
    fs::create_dir_all(&empty).unwrap();

    assert!(maintenance(&home, project("existing")).unwrap());
    assert_eq!(layout(&existing).spec, existing.join("docs/product.md"));
    let changed = record_outcome(&mut home, project("existing"), &existing, "search is fast");
    assert_eq!(changed.unwrap(), [existing.join("docs/product.md")]);
    assert_eq!(
        fs::read_to_string(existing.join("docs/product.md")).unwrap(),
        "# Product\nsearch is fast\n"
    );
    assert!(!existing.join("docs/spec.md").exists());

    record_outcome(&mut home, project("empty"), &empty, "first criterion").unwrap();
    assert_eq!(layout(&empty).spec, empty.join("docs/spec.md"));
    assert_eq!(layout(&empty).criteria, empty.join("docs/acceptance.md"));
    assert_eq!(
        fs::read_to_string(empty.join("docs/spec.md")).unwrap(),
        "first criterion\n"
    );
}

#[test]
fn honor_spec_opt_out() {
    let path = scratch("optout");
    let mut home = home(&path);
    let folder = path.join("project");
    fs::create_dir_all(&folder).unwrap();
    set_maintenance(&mut home, project("project"), false).unwrap();

    let changed = record_outcome(&mut home, project("project"), &folder, "change").unwrap();

    assert_eq!(changed, Vec::<std::path::PathBuf>::new());
    assert!(!folder.join("docs").exists());
}

#[test]
fn separate_instructions() {
    let path = scratch("instructions");
    let mut home = home(&path);
    let folder = path.join("project");
    init(&folder);
    fs::write(folder.join("AGENTS.md"), "# Human notes\n").unwrap();
    let id = project("project");

    for shared in ["use tabs", "run the checks"] {
        save_instructions(&mut home, id, &folder, shared, "my token is hunter2").unwrap();
    }

    let written = fs::read_to_string(folder.join("AGENTS.md")).unwrap();
    assert!(written.starts_with("# Human notes\n"));
    assert!(written.contains("run the checks"));
    assert!(!written.contains("use tabs"));
    assert!(!written.contains("hunter2"));
    assert_eq!(
        private_instructions(&home, id).unwrap().unwrap(),
        "my token is hunter2"
    );
    let git = |arguments: &[&str]| {
        let output = Command::new("git")
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .arg("-C")
            .arg(&folder)
            .args(arguments)
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["add", "-A"]);
    git(&["commit", "-qm", "instructions"]);
    assert!(!git(&["log", "-p"]).contains("hunter2"));
}

#[test]
fn report_spec_drift() {
    let path = scratch("drift");
    let repository = path.join("repository");
    for (file, content) in [
        (
            "docs/spec.md",
            "search_limit_ms: 10\nretries: 3\npage_size: 50\n",
        ),
        ("README.md", "search_limit_ms = 25\n"),
        (
            "src/search.rs",
            "const search_limit_ms = 25;\nconst retries = 3;\n",
        ),
        (
            "tests/search.rs",
            "assert_eq!(search_limit_ms, 25);\nretries = 3\n",
        ),
    ] {
        let file = repository.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }
    let sources = Sources {
        spec: "docs/spec.md",
        documentation: "README.md",
        code: "src/search.rs",
        tests: "tests/search.rs",
    };

    let drift = spec_drift(
        &repository,
        &sources,
        &["search_limit_ms", "retries", "page_size"],
    );

    let cited: Vec<_> = drift
        .unwrap()
        .into_iter()
        .map(|found| {
            let readings: Vec<_> = found
                .readings
                .into_iter()
                .map(|reading| format!("{}={}", reading.location, reading.value))
                .collect();
            (found.setting, readings.join(" "))
        })
        .collect();
    assert_eq!(
        cited,
        [
            (
                "search_limit_ms".to_owned(),
                "docs/spec.md:1=10 README.md:1=25 src/search.rs:1=25 tests/search.rs:1=25"
                    .to_owned()
            ),
            ("page_size".to_owned(), "docs/spec.md:3=50".to_owned()),
        ]
    );
}

#[test]
fn apply_single_correction() {
    let path = scratch("correction");
    let mut home = home(&path);
    let project = ProjectId(1);
    let mut current = Interaction::default();

    correct(&mut home, project, &mut current, "shorter", "answer-1").unwrap();
    assert_eq!(current.corrections(), ["shorter"]);
    assert_eq!(Interaction::default().corrections(), Vec::<String>::new());
    assert_eq!(suggestions(&home, project).unwrap(), []);
    assert_eq!(applicable(&home, project).unwrap(), Vec::<String>::new());
    assert_eq!(
        instructions(&home, NavigationTarget::Project(project)).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn suppress_dismissed_advice() {
    let path = scratch("advice");
    let mut home = home(&path);
    let project = ProjectId(1);
    let cited = |home: &_| -> Vec<Vec<String>> {
        suggestions(home, project)
            .unwrap()
            .into_iter()
            .map(|suggestion| suggestion.evidence)
            .collect()
    };
    for evidence in ["a", "a", "b"] {
        note_correction(&mut home, project, "shorter", evidence).unwrap();
    }
    assert_eq!(cited(&home), [["a", "b"]]);
    assert_eq!(suggestions(&home, ProjectId(2)).unwrap(), []);

    dismiss(&mut home, project, Advice::Preference, "shorter").unwrap();
    note_correction(&mut home, project, "shorter", "b").unwrap();
    assert_eq!(cited(&home), Vec::<Vec<String>>::new());

    note_correction(&mut home, project, "shorter", "c").unwrap();
    assert_eq!(cited(&home), [["a", "b", "c"]]);
}

#[test]
fn propose_verifiable_guard() {
    let path = scratch("guard");
    let mut home = home(&path);
    let project = ProjectId(1);
    for feedback in ["one", "two"] {
        note_failure(&mut home, project, "feels slow", feedback, false).unwrap();
    }
    assert_eq!(suggestions(&home, project).unwrap(), []);

    note_failure(&mut home, project, "index missing", "run-1", true).unwrap();
    assert_eq!(suggestions(&home, project).unwrap(), []);
    note_failure(&mut home, project, "index missing", "run-2", true).unwrap();

    let proposed = suggestions(&home, project).unwrap();
    assert_eq!(proposed.len(), 1);
    assert_eq!(proposed[0].kind, Advice::Guard);
    assert_eq!(proposed[0].subject, "index missing");
    assert_eq!(proposed[0].evidence, ["run-1", "run-2"]);
    assert_eq!(applicable(&home, project).unwrap(), Vec::<String>::new());
    assert_eq!(
        instructions(&home, NavigationTarget::Project(project)).unwrap(),
        Vec::<String>::new()
    );
}
