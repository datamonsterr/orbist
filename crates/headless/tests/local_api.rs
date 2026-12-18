#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{fs, thread, time::Duration};

use orbist_domain::projects::NavigationTarget;
use orbist_domain::tasks::AttemptId;
use orbist_protocol::{
    Capture, CardKind, Command, CrewStatus, LocalReply, LocalRequest, RequestId,
};
use support::{Client, agent, coordinator, scratch, worker};

const ASKS: &str = r#"
read line
echo '{"type":"control_request","request_id":"a","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"cargo publish"}}}'
read reply
case "$reply" in *'"allow"'*) said=allowed ;; *) said=denied ;; esac
printf '{"type":"result","is_error":false,"session_id":"s1","result":"%s","usage":{"input_tokens":3,"output_tokens":4}}\n' "$said"
"#;

#[test]
fn a_service_runs_an_ask_and_keeps_its_approval_across_a_restart() {
    let dir = scratch("local-api");
    let bin = agent(&dir, ASKS);
    let state = dir.join("home");
    let (home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    let mut watcher = Client::connect(&state);
    watcher.send(&LocalRequest::Watch);

    let accepted = client.call(&LocalRequest::Submit(Command::Ask {
        request: RequestId("request-1".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("publish it".into()),
    }));
    let LocalReply::Accepted { task } = accepted else {
        panic!("{accepted:?}");
    };
    let asked = loop {
        let view = watcher.view();
        if let Some(approval) = view.approvals.first() {
            assert_eq!(view.mates[0].crew[0].status, CrewStatus::Asking);
            assert_eq!(view.cards[0].kind, CardKind::Approval);
            break approval.clone();
        }
    };
    assert_eq!(asked.task, task);
    assert_eq!(asked.summary, "Claude wants to run `cargo publish`");
    drop(home);

    let (home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    let view = client.view_after(&LocalRequest::View);
    assert_eq!(view.approvals, std::slice::from_ref(&asked));
    thread::sleep(Duration::from_millis(500));
    assert_eq!(client.view_after(&LocalRequest::View).approvals.len(), 1);

    let approve = LocalRequest::Approve {
        lifetime: orbist_protocol::local::ApprovalLifetime::Once,
        approval: asked.id.clone(),
        allow: true,
    };
    assert_eq!(client.call(&approve), LocalReply::Done);
    let finished = client.until(|view| {
        view.runs
            .iter()
            .any(|run| run.task == task && run.status == CrewStatus::Landed)
    });
    assert_eq!(finished.runs[0].detail, "allowed");
    assert_eq!(finished.turns[0].tokens, 7);
    assert_eq!(finished.approvals, []);
    assert_eq!(finished.mates[0].history, ["publish it"]);
    assert!(finished.logins.iter().any(|login| login.system));
    assert!(matches!(client.call(&approve), LocalReply::Refused { .. }));
    drop((client, watcher, home));
    let store = orbist_store::Store::open(&state.join("orbist.redb")).unwrap();
    let copy = orbist_fleet::Checkpoint::latest(&store, &AttemptId(task.clone()))
        .unwrap()
        .unwrap();
    assert_eq!(copy.evidence.objective, "publish it");
}

#[test]
fn a_worker_reports_its_installed_agents_to_the_home() {
    let dir = scratch("discovery");
    let bin = agent(&dir, ASKS);
    let state = dir.join("home");
    let (_home, printed) = coordinator(&state, &bin, &["--offer", "box=worker"]);
    let token = printed
        .iter()
        .find_map(|line| line.strip_prefix("offer box "))
        .unwrap();
    let mut client = Client::connect(&state);
    let _worker = worker(&dir.join("box"), &bin, "box", token);

    let view = client.until(|view| !view.machines.is_empty());
    assert_eq!(view.machines[0].name, "box");
    assert_eq!(view.machines[0].drivers, ["claude 9.9"]);
}

fn repeated_ask(text: &str) -> LocalRequest {
    LocalRequest::Submit(Command::Ask {
        request: RequestId("lost-reply".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed(text.into()),
    })
}

#[test]
fn replay_ask_after_lost_reply_and_restart() {
    let dir = scratch("lost");
    let bin = agent(&dir, ASKS);
    let state = dir.join("home");
    let ask = repeated_ask("prepare a release");
    let task = {
        let (_home, _) = coordinator(&state, &bin, &[]);
        let mut writer = Client::connect(&state);
        writer.send(&ask);
        let observed = Client::connect(&state).until(|v| !v.approvals.is_empty());
        observed.approvals[0].task.clone()
    };
    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut retry = Client::connect(&state);
    assert_eq!(
        retry.call(&ask),
        LocalReply::Accepted { task: task.clone() }
    );
    assert!(matches!(
        retry.call(&repeated_ask("different input")),
        LocalReply::Refused { .. }
    ));
    let view = retry.view_after(&LocalRequest::View);
    assert_eq!(view.mates[0].history, ["prepare a release"]);
    assert_eq!(view.runs.len(), 1);
    assert_eq!(view.runs[0].task, task);
}

#[test]
fn opposing_clients_spend_one_approval() {
    let dir = scratch("race");
    let bin = agent(&dir, ASKS);
    let state = dir.join("home");
    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut left = Client::connect(&state);
    let mut right = Client::connect(&state);
    assert!(matches!(
        left.call(&repeated_ask("publish")),
        LocalReply::Accepted { .. }
    ));
    let view = right.until(|v| !v.approvals.is_empty());
    let decision = |allow| LocalRequest::Approve {
        lifetime: orbist_protocol::local::ApprovalLifetime::Once,
        approval: view.approvals[0].id.clone(),
        allow,
    };
    left.send(&decision(true));
    right.send(&decision(false));
    let replies = (left.receive(), right.receive());
    assert!(
        matches!(
            replies,
            (LocalReply::Done, LocalReply::Refused { .. })
                | (LocalReply::Refused { .. }, LocalReply::Done)
        ),
        "{replies:?}"
    );
    let finished = left.until(|v| v.runs[0].status == CrewStatus::Landed);
    assert_eq!(
        finished.runs[0].detail,
        if replies.0 == LocalReply::Done {
            "allowed"
        } else {
            "denied"
        }
    );
    assert_eq!(finished.approvals, []);
    assert_eq!(finished.turns.len(), 1);
}

#[test]
fn authorize_worker_during_active_work() {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let bin = agent(dir, ASKS);
    let state = dir.join("home");
    let (_home, printed) = coordinator(&state, &bin, &["--offer", "box=worker"]);
    let mut client = Client::connect(&state);
    let LocalReply::Accepted { task } = client.call(&repeated_ask("prepare a release")) else {
        panic!("expected an active task");
    };
    let before = client.until(|v| !v.approvals.is_empty());
    assert_eq!(before.machines, []);
    let token = printed
        .iter()
        .find_map(|line| line.strip_prefix("offer box "))
        .unwrap();
    let installed = agent(&dir.join("target"), ASKS);
    let _worker = worker(&dir.join("box"), &installed, "box", token);
    let enrolled = client.until(|v| {
        v.machines
            .iter()
            .any(|m| m.name == "box" && !m.drivers.is_empty())
    });
    assert_eq!(enrolled.machines[0].drivers, ["claude 9.9"]);
    assert_eq!(enrolled.approvals, before.approvals);
    assert_eq!(
        client.call(&LocalRequest::Approve {
            lifetime: orbist_protocol::local::ApprovalLifetime::Once,
            approval: before.approvals[0].id.clone(),
            allow: true
        }),
        LocalReply::Done
    );
    let finished = client.until(|v| {
        v.runs
            .iter()
            .any(|r| r.task == task && r.status == CrewStatus::Landed)
    });
    assert_eq!(finished.runs[0].detail, "allowed");
}

const STALLS_WITH_SESSION: &str = r#"
read line
echo '{"type":"system","subtype":"init","session_id":"s1"}'
while read -r _; do :; done
"#;

const FINISHES: &str = r#"
read line
echo '{"type":"result","is_error":false,"session_id":"s2","result":"recovered reply"}'
"#;

const ECHOES_PROMPT: &str = r#"
read line
printf '%s\n' "$line" > prompt.log
echo '{"type":"result","is_error":false,"session_id":"s1","result":"checked"}'
"#;

#[test]
fn interrupted_turn_resumes_or_shows_actionable_gap() {
    let dir = scratch("i01-e11-turn-recovery");
    let bin = agent(&dir, STALLS_WITH_SESSION);
    let state = dir.join("home");
    let (home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);

    let accepted = client.call(&LocalRequest::Submit(Command::Ask {
        request: RequestId("turn-1".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("draft the release notes".into()),
    }));
    let LocalReply::Accepted { task } = accepted else {
        panic!("{accepted:?}");
    };
    let checkpoint_key = format!("checkpoint/{task}");
    loop {
        let LocalReply::Records { records } = client.call(&LocalRequest::Records {
            scope: "engine".into(),
        }) else {
            panic!("expected engine records");
        };
        if records
            .iter()
            .any(|record| record["key"].as_str() == Some(checkpoint_key.as_str()))
        {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(
        client.call(&LocalRequest::ExpireSession { task: task.clone() }),
        LocalReply::Done
    );
    drop((client, home));

    let finished_bin = agent(&dir.join("after"), FINISHES);
    let (_home, _) = coordinator(&state, &finished_bin, &[]);
    let mut client = Client::connect(&state);
    let gap = client.until(|v| {
        v.runs
            .iter()
            .any(|r| r.task == task && r.status == CrewStatus::Failed)
    });
    let run = gap.runs.iter().find(|r| r.task == task).unwrap();
    assert!(run.detail.contains("Session gap"), "{}", run.detail);
    assert!(run.detail.contains("session expired"), "{}", run.detail);

    assert_eq!(
        client.call(&LocalRequest::Retry { task: task.clone() }),
        LocalReply::Done
    );
    let recovered = client.until(|v| {
        v.runs
            .iter()
            .any(|r| r.task == task && r.status == CrewStatus::Landed)
    });
    let done = recovered.runs.iter().find(|r| r.task == task).unwrap();
    assert_eq!(done.detail, "recovered reply");
    let LocalReply::Records { records } = client.call(&LocalRequest::Records {
        scope: "engine".into(),
    }) else {
        panic!("expected engine records");
    };
    let checkpoint = records
        .iter()
        .find(|record| record["key"].as_str() == Some(checkpoint_key.as_str()))
        .unwrap();
    assert_eq!(checkpoint["value"]["completed"], true);
}

#[test]
fn taught_lesson_recalled_in_scope_and_disabled_runbook_never_runs() {
    let dir = scratch("i01-e12-lessons");
    let proj_a = dir.join("alpha");
    let proj_b = dir.join("beta");
    fs::create_dir_all(&proj_a).unwrap();
    fs::create_dir_all(&proj_b).unwrap();
    let bin = agent(&dir, ECHOES_PROMPT);
    let state = dir.join("home");
    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);

    assert_eq!(
        client.call(&LocalRequest::AddProject {
            folder: proj_a.to_string_lossy().into_owned(),
            goal: "Alpha".into(),
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::AddProject {
            folder: proj_b.to_string_lossy().into_owned(),
            goal: "Beta".into(),
        }),
        LocalReply::Done
    );
    let view = client.view_after(&LocalRequest::View);
    let mut ids = view.mates.iter().filter_map(|mate| match mate.target {
        NavigationTarget::Project(id) => Some((mate.name.clone(), id)),
        NavigationTarget::Global => None,
    });
    let (_, id_a) = ids.next().unwrap();
    let (_, id_b) = ids.next().unwrap();

    assert_eq!(
        client.call(&LocalRequest::TeachLesson {
            project: id_a.0,
            lesson: "always verify migrations".into(),
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::SaveRunbook {
            project: id_a.0,
            name: "deploy".into(),
            steps: "run smoke tests".into(),
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::EnableRunbook {
            project: id_a.0,
            name: "deploy".into(),
            enabled: false,
        }),
        LocalReply::Done
    );

    let LocalReply::Output(recalled_a) =
        client.call(&LocalRequest::RecallLessons { project: id_a.0 })
    else {
        panic!("expected lessons output for alpha");
    };
    let applicable_a = recalled_a["applicable"].as_array().unwrap();
    assert_eq!(applicable_a.len(), 1);
    assert_eq!(applicable_a[0].as_str(), Some("always verify migrations"));

    let LocalReply::Output(recalled_b) =
        client.call(&LocalRequest::RecallLessons { project: id_b.0 })
    else {
        panic!("expected lessons output for beta");
    };
    assert_eq!(recalled_b["applicable"], serde_json::json!([]));

    let accepted = client.call(&LocalRequest::Submit(Command::Ask {
        request: RequestId("lesson-task".into()),
        target: NavigationTarget::Project(id_a),
        capture: Capture::Typed("prepare schema change".into()),
    }));
    let LocalReply::Accepted { task } = accepted else {
        panic!("{accepted:?}");
    };
    client.until(|v| {
        v.runs
            .iter()
            .any(|r| r.task == task && r.status == CrewStatus::Landed)
    });
    let prompt = fs::read_to_string(proj_a.join("prompt.log")).unwrap();
    assert!(prompt.contains("always verify migrations"), "{prompt}");
    assert!(!prompt.contains("run smoke tests"), "{prompt}");
}

#[test]
fn bounded_task_commands_stop_on_runaway_limit_and_withdrawal() {
    let dir = scratch("i01-e13-commands");
    let bin = agent(&dir, FINISHES);
    let state = dir.join("home");
    let (home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);

    let LocalReply::Accepted { task } = client.call(&LocalRequest::Submit(Command::Ask {
        request: RequestId("cmd-task".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("run checks".into()),
    })) else {
        panic!("expected accepted task");
    };
    client.until(|v| {
        v.runs
            .iter()
            .any(|r| r.task == task && r.status == CrewStatus::Landed)
    });

    let ungranted = client.call(&LocalRequest::RunCommand {
        task: task.clone(),
        command: "echo hi".into(),
    });
    assert!(
        matches!(&ungranted, LocalReply::Refused { reason } if reason.contains("no command grant")),
        "{ungranted:?}"
    );

    assert_eq!(
        client.call(&LocalRequest::AllowCommands {
            task: task.clone(),
            limit: 2,
        }),
        LocalReply::Done
    );
    let failing = "echo https://user:canary-secret@example.invalid/api && exit 1";
    for _ in 0..2 {
        let LocalReply::Output(ran) = client.call(&LocalRequest::RunCommand {
            task: task.clone(),
            command: failing.into(),
        }) else {
            panic!("expected command output");
        };
        assert_eq!(ran["succeeded"], false);
        assert!(!ran["output"].as_str().unwrap().contains("canary-secret"));
    }
    let stopped = client.call(&LocalRequest::RunCommand {
        task: task.clone(),
        command: failing.into(),
    });
    assert!(
        matches!(&stopped, LocalReply::Refused { reason } if reason.contains("kept failing")),
        "{stopped:?}"
    );
    let LocalReply::Output(record) =
        client.call(&LocalRequest::CommandRecord { task: task.clone() })
    else {
        panic!("expected command record");
    };
    assert_eq!(record["stopped"].as_str(), Some("Repeated"));
    assert!(!record.to_string().contains("canary-secret"));

    assert_eq!(
        client.call(&LocalRequest::AllowCommands {
            task: task.clone(),
            limit: 2,
        }),
        LocalReply::Done
    );
    let LocalReply::Output(ok) = client.call(&LocalRequest::RunCommand {
        task: task.clone(),
        command: "echo ok".into(),
    }) else {
        panic!("expected command output");
    };
    assert_eq!(ok["succeeded"], true);

    assert_eq!(
        client.call(&LocalRequest::WithdrawCommands { task: task.clone() }),
        LocalReply::Done
    );
    let withdrawn = client.call(&LocalRequest::RunCommand {
        task: task.clone(),
        command: "echo ok".into(),
    });
    assert!(
        matches!(&withdrawn, LocalReply::Refused { reason } if reason.contains("withdrawn")),
        "{withdrawn:?}"
    );
    let LocalReply::Output(after) = client.call(&LocalRequest::CommandRecord { task }) else {
        panic!("expected command record");
    };
    assert_eq!(after["stopped"].as_str(), Some("Withdrawn"));
    drop((client, home));
    let journal = orbist_store::Store::open(&state.join("commands.redb")).unwrap();
    let exported = journal.export(&[orbist_store::Scope::Engine]).unwrap();
    assert!(
        !serde_json::to_string(&exported)
            .unwrap()
            .contains("canary-secret")
    );
}

#[test]
fn heavy_commands_settings_and_job_cleanup_use_production_services() {
    orbist_trace::skip!("Exercise the service in a temporary folder");
    let dir = scratch("heavy-wiring");
    let bin = agent(&dir, FINISHES);
    let state = dir.join("home");
    let (home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);

    let LocalReply::Accepted { task } = client.call(&LocalRequest::Submit(Command::Ask {
        request: RequestId("heavy-task".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("run checks".into()),
    })) else {
        panic!("expected accepted task");
    };
    client.until(|v| {
        v.runs
            .iter()
            .any(|r| r.task == task && r.status == CrewStatus::Landed)
    });

    assert_eq!(
        client.call(&LocalRequest::AllowCommands {
            task: task.clone(),
            limit: 2,
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::SetHeavyConfig {
            allowlist: vec!["echo heavy".into()],
            pre_hook: None,
            post_hook: None,
        }),
        LocalReply::Done
    );
    let hooks = state.join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    let pre = hooks.join("pre");
    fs::write(&pre, "#!/bin/sh\necho vetoed by hook\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&pre, fs::Permissions::from_mode(0o755)).unwrap();
    }
    match client.call(&LocalRequest::RunDeviceHeavy {
        task: task.clone(),
        command: "echo heavy".into(),
    }) {
        LocalReply::Output(report) => {
            assert_eq!(report["started"], false, "{report}");
            assert!(report["hook_failure"].as_str().unwrap().contains("vetoed"));
        }
        LocalReply::Refused { reason } => assert!(reason.contains("machine is"), "{reason}"),
        other => panic!("unexpected {other:?}"),
    }
    fs::remove_file(&pre).unwrap();
    match client.call(&LocalRequest::RunDeviceHeavy {
        task,
        command: "echo heavy".into(),
    }) {
        LocalReply::Output(report) => {
            assert_eq!(report["started"], true, "{report}");
            assert!(report["output"].as_str().unwrap().contains("background"));
            let mut finished = None;
            for _ in 0..100 {
                let LocalReply::Output(status) = client.call(&LocalRequest::HeavyStatus) else {
                    panic!("expected the heavy status");
                };
                if status["last"].is_object() {
                    finished = Some(status["last"].clone());
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let finished = finished.expect("the heavy job finishes");
            assert_eq!(finished["succeeded"], true, "{finished}");
            assert!(finished["output"].as_str().unwrap().contains("heavy"));
        }
        LocalReply::Refused { reason } => assert!(reason.contains("machine is"), "{reason}"),
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(
        client.call(&LocalRequest::StopHeavy),
        LocalReply::Refused { .. }
    ));

    verify_installation(&mut client, &state);
    drop((client, home));
}

fn verify_installation(client: &mut Client, state: &std::path::Path) {
    orbist_trace::skip!("Check installation receipts and scoped cleanup");
    let LocalReply::Output(receipt) = client.call(&LocalRequest::ApplySetting {
        name: "theme".into(),
        revision: 1,
        value: "dark".into(),
    }) else {
        panic!("expected a receipt");
    };
    assert_eq!(receipt["value"], "dark");
    assert_eq!(
        fs::read_to_string(state.join("settings").join("theme")).unwrap(),
        "dark"
    );
    let refused = client.call(&LocalRequest::ApplySetting {
        name: "../escape".into(),
        revision: 1,
        value: "x".into(),
    });
    assert!(matches!(refused, LocalReply::Refused { .. }), "{refused:?}");
    let LocalReply::Output(listed) = client.call(&LocalRequest::AppliedSettings) else {
        panic!("expected receipts");
    };
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");

    let LocalReply::Output(cleanup) = client.call(&LocalRequest::CleanupJobs {
        scope: "commands".into(),
    }) else {
        panic!("expected a cleanup report");
    };
    assert_eq!(cleanup["terminated"], serde_json::json!([]), "{cleanup}");
    assert_eq!(cleanup["unresolved"], serde_json::json!([]), "{cleanup}");
}

#[test]
fn pinned_task_survives_retention_and_scrubbed_export_reopens() {
    let dir = scratch("i01-e14-retention");
    let bin = agent(&dir, FINISHES);
    let state = dir.join("home");
    let (home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);

    let LocalReply::Accepted { task: pinned } = client.call(&LocalRequest::Submit(Command::Ask {
        request: RequestId("retain-pinned".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("keep https://user:retain-secret@example.invalid/item".into()),
    })) else {
        panic!("expected pinned task");
    };
    let LocalReply::Accepted { task: expired } = client.call(&LocalRequest::Submit(Command::Ask {
        request: RequestId("retain-expired".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("drop this old task".into()),
    })) else {
        panic!("expected expired task");
    };
    client.until(|v| {
        v.runs
            .iter()
            .filter(|r| r.status == CrewStatus::Landed)
            .count()
            >= 2
    });

    assert_eq!(
        client.call(&LocalRequest::PinTask {
            task: pinned.clone(),
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::CloseTask {
            task: pinned.clone(),
            at: 1,
        }),
        LocalReply::Done
    );
    assert_eq!(
        client.call(&LocalRequest::CloseTask {
            task: expired.clone(),
            at: 1,
        }),
        LocalReply::Done
    );
    assert!(matches!(
        client.call(&LocalRequest::RetainTasks {
            cutoff: 10,
            confirmed: false,
        }),
        LocalReply::Refused { .. }
    ));
    let LocalReply::Output(retained) = client.call(&LocalRequest::RetainTasks {
        cutoff: 10,
        confirmed: true,
    }) else {
        panic!("expected retention output");
    };
    let removed: Vec<&str> = retained["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry.as_str().unwrap())
        .collect();
    assert_eq!(removed, [expired.as_str()]);

    let LocalReply::Output(exported_value) = client.call(&LocalRequest::ExportHistory) else {
        panic!("expected export output");
    };
    let wire = exported_value.to_string();
    assert!(!wire.contains("retain-secret"), "{wire}");
    assert!(!wire.contains("drop this old task"), "{wire}");
    let exported: orbist_store::Export = serde_json::from_value(exported_value).unwrap();
    drop((client, home));

    let reopened_state = dir.join("reopened");
    fs::create_dir_all(&reopened_state).unwrap();
    orbist_store::Store::open(&reopened_state.join("orbist.redb"))
        .unwrap()
        .import(exported)
        .unwrap();
    let (_reopened_home, _) = coordinator(&reopened_state, &bin, &[]);
    let mut reopened_client = Client::connect(&reopened_state);
    let view = reopened_client.view_after(&LocalRequest::View);
    assert_eq!(view.mates[0].history.len(), 1);
    assert!(view.mates[0].history[0].contains("[masked]"));
    assert!(!view.mates[0].history[0].contains("retain-secret"));
}
