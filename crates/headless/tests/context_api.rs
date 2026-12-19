#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic, clippy::too_many_lines)]

mod support;

use std::fs;
use std::path::Path;
use std::process::Command;

use orbist_domain::projects::{GitTarget, NavigationTarget, ProjectId};
use orbist_protocol::{
    Capture, CardKind, Command as AskCommand, KnowledgeKind, LocalReply, LocalRequest, ProjectEdit,
    RequestId, fleet,
};
use support::{Client, agent, coordinator, scratch};

fn init_repo(path: &Path, branch: &str, remote: Option<&str>) {
    fs::create_dir_all(path).unwrap();
    let run = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(path)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    };
    run(&["init", "-b", branch]);
    run(&["config", "user.email", "test@orbist.invalid"]);
    run(&["config", "user.name", "Orbist Test"]);
    fs::write(path.join("README.md"), "# Test repo\n").unwrap();
    run(&["add", "README.md"]);
    run(&["commit", "-m", "init"]);
    if let Some(url) = remote {
        run(&["remote", "add", "origin", url]);
    }
}

#[test]
fn multi_repo_workspaces_knowledge_artifacts_and_context_work_end_to_end() {
    let dir = scratch("context-api");
    let bin = agent(
        &dir,
        "printf '{\"type\":\"result\",\"is_error\":false,\"session_id\":\"s1\",\"result\":\"ok\",\"usage\":{\"input_tokens\":1,\"output_tokens\":2}}\\n'\n",
    );
    let state = dir.join("home");
    let repo_a = dir.join("apps").join("ios");
    let repo_b = dir.join("apps").join("web");
    let repo_moved = dir.join("moved").join("web");
    let app_root = dir.join("apps");
    init_repo(
        &repo_a,
        "main",
        Some("https://example.invalid/acme/ios.git"),
    );
    init_repo(
        &repo_b,
        "feature-web",
        Some("https://example.invalid/acme/web.git"),
    );

    let (home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);

    assert_eq!(
        client.call(&LocalRequest::AddProject {
            folder: app_root.to_string_lossy().into_owned(),
            goal: "Ship multi-repo apps".into(),
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::AddRepository {
            project: 1,
            folder: repo_a.to_string_lossy().into_owned(),
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::AddRepository {
            project: 1,
            folder: repo_b.to_string_lossy().into_owned(),
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::SelectRepository {
            project: 1,
            repository: 1,
        }),
        LocalReply::Done
    );
    let LocalReply::Output(git_out) = client.call(&LocalRequest::RunGit {
        target: GitTarget {
            project: ProjectId(1),
            repository: 1,
            revision: 1,
        },
        arguments: vec!["rev-parse".into(), "--abbrev-ref".into(), "HEAD".into()],
    }) else {
        panic!("expected git output");
    };
    assert_eq!(git_out["output"].as_str().unwrap().trim(), "feature-web");

    assert_eq!(
        client.call(&LocalRequest::MoveRepository {
            project: 1,
            repository: 1,
            destination: repo_moved.to_string_lossy().into_owned(),
        }),
        LocalReply::Done
    );
    assert!(repo_moved.join("README.md").is_file());
    assert_eq!(
        client.call(&LocalRequest::RemoveRepository {
            project: 1,
            repository: 1,
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::EditProject {
            project: 1,
            edit: ProjectEdit::Priority("High".into()),
        }),
        LocalReply::Done
    );

    let LocalReply::Accepted { task: global_task } =
        client.call(&LocalRequest::Submit(AskCommand::Ask {
            request: RequestId("ws-default-1".into()),
            target: NavigationTarget::Global,
            capture: Capture::Typed("default workspace task".into()),
        }))
    else {
        panic!("expected accepted global task");
    };
    assert!(matches!(
        client.call(&LocalRequest::CreateWorkspace {
            name: "client".into(),
        }),
        LocalReply::Output(_)
    ));
    assert_eq!(
        client.call(&LocalRequest::SwitchWorkspace {
            workspace: "client".into(),
        }),
        LocalReply::Done
    );
    let switched_view = client.view_after(&LocalRequest::View);
    assert_eq!(switched_view.workspace, "client");
    assert_eq!(switched_view.workspaces.len(), 2);
    assert_eq!(switched_view.mates.len(), 1);
    assert_eq!(switched_view.mates[0].history, Vec::<String>::new());

    assert_eq!(
        client.call(&LocalRequest::SwitchWorkspace {
            workspace: "default".into(),
        }),
        LocalReply::Done
    );
    let back_view = client.view_after(&LocalRequest::View);
    assert_eq!(back_view.workspace, "default");
    assert_eq!(back_view.mates.len(), 2);
    assert_eq!(back_view.mates[0].history, ["default workspace task"]);

    let source_doc = app_root.join("notes.md");
    fs::write(&source_doc, "Use sentence case across buttons.").unwrap();
    assert_eq!(
        client.call(&LocalRequest::SaveKnowledge {
            id: "k-notes".into(),
            collection: "style".into(),
            kind: KnowledgeKind::Finding,
            text: "Use sentence case".into(),
            source: source_doc.to_string_lossy().into_owned(),
        }),
        LocalReply::Done
    );
    let LocalReply::Output(k_list) = client.call(&LocalRequest::ListKnowledge) else {
        panic!("expected knowledge output");
    };
    assert_eq!(k_list["entries"].as_array().unwrap().len(), 1);
    assert_eq!(k_list["entries"][0]["missing"], false);

    assert_eq!(
        client.call(&LocalRequest::EnableKnowledgeCollection {
            collection: "style".into(),
            enabled: false,
        }),
        LocalReply::Done
    );
    let LocalReply::Output(disabled_list) = client.call(&LocalRequest::ListKnowledge) else {
        panic!("expected knowledge output");
    };
    assert_eq!(disabled_list["entries"], serde_json::json!([]));
    assert_eq!(
        client.call(&LocalRequest::EnableKnowledgeCollection {
            collection: "style".into(),
            enabled: true,
        }),
        LocalReply::Done
    );
    fs::remove_file(&source_doc).unwrap();
    let LocalReply::Output(missing_list) = client.call(&LocalRequest::ListKnowledge) else {
        panic!("expected knowledge output");
    };
    assert_eq!(missing_list["entries"][0]["missing"], true);
    assert_eq!(
        client.call(&LocalRequest::NoteKnowledgeUsed {
            task: global_task,
            entry: "k-notes".into(),
        }),
        LocalReply::Done
    );

    let LocalReply::Accepted { task: proj_task } =
        client.call(&LocalRequest::Submit(AskCommand::Ask {
            request: RequestId("proj-task-1".into()),
            target: NavigationTarget::Project(ProjectId(1)),
            capture: Capture::Typed("generate release artifact".into()),
        }))
    else {
        panic!("expected accepted project task");
    };
    let png_path = repo_a.join("shot.png");
    let mut png = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    png.extend_from_slice(&640u32.to_be_bytes());
    png.extend_from_slice(&480u32.to_be_bytes());
    png.resize(32, 0);
    fs::write(&png_path, &png).unwrap();
    assert_eq!(
        client.call(&LocalRequest::ShareArtifact {
            task: proj_task.clone(),
            name: "shot.png".into(),
        }),
        LocalReply::Done
    );
    let LocalReply::Output(opened) = client.call(&LocalRequest::OpenArtifact {
        task: proj_task.clone(),
        name: "shot.png".into(),
    }) else {
        panic!("expected opened artifact");
    };
    assert!(
        opened["details"].as_str().unwrap().contains("640 × 480"),
        "{opened:?}"
    );
    fs::remove_file(&png_path).unwrap();
    let artifact_view = client.view_after(&LocalRequest::View);
    assert!(
        artifact_view
            .artifacts
            .iter()
            .any(|a| a.name == "shot.png" && a.missing)
    );

    let custom_spec = repo_a.join("spec").join("overview.md");
    assert_eq!(
        client.call(&LocalRequest::SetSpecLocation {
            project: 1,
            path: "spec/overview.md".into(),
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::PublishSpec {
            project: 1,
            update: "u-spec-1".into(),
            base: String::new(),
            content: "# Custom Spec\nUpdated content.\n".into(),
        }),
        LocalReply::Done
    );
    assert!(custom_spec.is_file());

    assert_eq!(
        client.call(&LocalRequest::Fleet(fleet::Action::LivingSpec {
            project: 1,
            enabled: false,
        })),
        LocalReply::Done
    );
    let before_spec = fs::read_to_string(&custom_spec).unwrap();
    assert_eq!(
        client.call(&LocalRequest::RecordEvidence {
            task: proj_task,
            criterion: Some("Artifact verified".into()),
            check: Some("png dimensions checked".into()),
            finish: true,
        }),
        LocalReply::Done
    );
    let after_spec = fs::read_to_string(&custom_spec).unwrap();
    assert_eq!(
        before_spec, after_spec,
        "disabled spec maintenance must not edit spec"
    );

    assert_eq!(
        client.call(&LocalRequest::SaveInstructions {
            project: 1,
            shared: "Run check before commit.".into(),
            private: "Keep private notes off shared AGENTS.md.".into(),
        }),
        LocalReply::Done
    );
    let agents_md = fs::read_to_string(repo_a.join("AGENTS.md")).unwrap();
    assert!(agents_md.contains("Run check before commit."));
    assert!(!agents_md.contains("Keep private notes"));

    fs::create_dir_all(repo_a.join("docs")).unwrap();
    fs::write(&custom_spec, "# Custom Spec\ntimeout = 30s\n").unwrap();
    fs::write(repo_a.join("docs").join("guide.md"), "timeout = 60s\n").unwrap();
    assert_eq!(
        client.call(&LocalRequest::CheckDrift {
            project: 1,
            spec: "spec/overview.md".into(),
            documentation: "docs/guide.md".into(),
            code: String::new(),
            tests: String::new(),
            settings: vec!["timeout".into()],
        }),
        LocalReply::Done
    );
    let drift_view = client.view_after(&LocalRequest::View);
    let drift_card = drift_view
        .cards
        .iter()
        .find(|card| card.kind == CardKind::Drift)
        .unwrap();
    assert!(
        drift_card.lead.contains("docs/guide.md:1=60s"),
        "{}",
        drift_card.lead
    );
    assert_eq!(
        client.call(&LocalRequest::Decide {
            card: drift_card.id.clone(),
            update: drift_card.update.clone(),
            answer: "Acknowledge".into(),
        }),
        LocalReply::Done
    );

    assert_eq!(
        client.call(&LocalRequest::Fleet(fleet::Action::Learning {
            enabled: true
        })),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::NoteCorrection {
            project: 1,
            correction: "use sentence case".into(),
            evidence: "title bar".into(),
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::NoteCorrection {
            project: 1,
            correction: "use sentence case".into(),
            evidence: "settings header".into(),
        }),
        LocalReply::Done
    );
    for evidence in ["first migration run", "second migration run"] {
        assert_eq!(
            client.call(&LocalRequest::NoteFailure {
                project: 1,
                failure: "migration panic on empty db".into(),
                evidence: evidence.into(),
                reproducible: true,
            }),
            LocalReply::Done
        );
    }
    let advice_view = client.view_after(&LocalRequest::View);
    assert!(
        advice_view
            .suggestions
            .iter()
            .any(|s| s.kind == "preference")
    );
    assert!(advice_view.suggestions.iter().any(|s| s.kind == "guard"));

    assert_eq!(
        client.call(&LocalRequest::ApproveSuggestion {
            project: 1,
            kind: "preference".into(),
            subject: "use sentence case".into(),
            wording: None,
            personal: false,
            receipt: "pref-receipt-1".into(),
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::PromotePreference {
            receipt: "pref-receipt-1".into(),
        }),
        LocalReply::Done
    );
    let promoted_view = client.view_after(&LocalRequest::View);
    assert!(
        promoted_view
            .preferences
            .iter()
            .any(|p| p.receipt == "pref-receipt-1" && p.personal)
    );
    assert_eq!(
        client.call(&LocalRequest::UndoPreference {
            receipt: "pref-receipt-1".into(),
        }),
        LocalReply::Done
    );
    let undone_view = client.view_after(&LocalRequest::View);
    assert_eq!(undone_view.preferences, []);

    drop((client, home));
    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut reopened = Client::connect(&state);
    let restarted_view = reopened.view_after(&LocalRequest::View);
    assert!(
        restarted_view
            .mates
            .iter()
            .find(|mate| mate.id == "project/1")
            .is_some_and(|mate| mate.spec_path == "spec/overview.md"
                && !mate.shared_instructions.is_empty()
                && !mate.private_instructions.is_empty()),
        "project spec and shared/private instructions must persist across restart"
    );
    assert!(
        restarted_view
            .knowledge
            .iter()
            .any(|node| node.id == "k-notes" && node.missing)
    );
}

#[test]
fn drift_check_refuses_uncomparable_and_clears_on_agreement() {
    let dir = scratch("drift-preserve-api");
    let bin = agent(
        &dir,
        "printf '{\"type\":\"result\",\"is_error\":false,\"session_id\":\"s1\",\"result\":\"ok\",\"usage\":{\"input_tokens\":1,\"output_tokens\":2}}\\n'\n",
    );
    let state = dir.join("home");
    let repo = dir.join("app");
    fs::create_dir_all(repo.join("docs")).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("docs/product.md"), "timeout = 30s\n").unwrap();
    fs::write(repo.join("src/app.rs"), "const timeout = 60s;\n").unwrap();

    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    assert_eq!(
        client.call(&LocalRequest::AddProject {
            folder: repo.to_string_lossy().into_owned(),
            goal: "Keep timeout aligned".into(),
        }),
        LocalReply::Done
    );

    assert_eq!(
        client.call(&LocalRequest::CheckDrift {
            project: 1,
            spec: "docs/product.md".into(),
            documentation: String::new(),
            code: String::new(),
            tests: String::new(),
            settings: vec![],
        }),
        LocalReply::Done
    );
    let drifted = client.view_after(&LocalRequest::View);
    let card = drifted
        .cards
        .iter()
        .find(|card| card.kind == CardKind::Drift)
        .unwrap();
    assert!(card.lead.contains("docs/product.md:1=30s"), "{}", card.lead);
    assert!(card.lead.contains("src/app.rs:1=60s"), "{}", card.lead);

    fs::remove_file(repo.join("src/app.rs")).unwrap();
    let refused = client.call(&LocalRequest::CheckDrift {
        project: 1,
        spec: "docs/product.md".into(),
        documentation: String::new(),
        code: String::new(),
        tests: String::new(),
        settings: vec![],
    });
    assert!(
        matches!(refused, LocalReply::Refused { ref reason } if reason.contains("no documentation, code or test files found")),
        "{refused:?}"
    );
    let preserved = client.view_after(&LocalRequest::View);
    assert!(
        preserved
            .cards
            .iter()
            .any(|existing| existing.kind == CardKind::Drift && existing.id == card.id)
    );

    fs::write(repo.join("src/app.rs"), "const timeout = 30s;\n").unwrap();
    assert_eq!(
        client.call(&LocalRequest::CheckDrift {
            project: 1,
            spec: "docs/product.md".into(),
            documentation: String::new(),
            code: String::new(),
            tests: String::new(),
            settings: vec![],
        }),
        LocalReply::Done
    );
    let cleared = client.view_after(&LocalRequest::View);
    assert!(
        !cleared
            .cards
            .iter()
            .any(|existing| existing.kind == CardKind::Drift)
    );
}
