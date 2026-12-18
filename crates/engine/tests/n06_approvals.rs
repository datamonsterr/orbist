#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use orbist_domain::projects::NavigationTarget;
use orbist_engine::desktop::{
    Approval, Ruled, decide_approval, decide_waiting, pending_approvals, queue_run,
    request_approval,
};
use orbist_engine::execution::Ask;
use orbist_engine::work;
use orbist_fleet::Coordinator;
use orbist_protocol::{Capture, Command, RequestId};
use support::{home, scratch};

fn started(home: &mut Coordinator) -> String {
    submit(home, "request-1")
}

fn submit(home: &mut Coordinator, request: &str) -> String {
    let command = Command::Ask {
        request: RequestId(request.into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("publish".into()),
    };
    let task = work::submit(home, "view", &command)
        .unwrap()
        .unwrap()
        .task
        .0;
    queue_run(home, &task).unwrap();
    task
}

fn waiting(home: &mut Coordinator, task: &str, detail: &str) -> Approval {
    let ask = Ask {
        tool: "shell".into(),
        detail: detail.into(),
    };
    match request_approval(home, task, &ask).unwrap() {
        Ruled::Waiting(approval) => *approval,
        other => panic!("expected a pending approval, got {other:?}"),
    }
}

#[test]
fn a_pending_approval_survives_a_restart() {
    let path = scratch("pending-approval");
    let mut first = home(&path);
    let task = started(&mut first);
    let asked = waiting(&mut first, &task, "git push");
    assert_eq!(waiting(&mut first, &task, "git push"), asked);
    drop(first);

    let mut reopened = home(&path);
    assert_eq!(
        pending_approvals(&reopened).unwrap(),
        std::slice::from_ref(&asked)
    );
    assert_eq!(waiting(&mut reopened, &task, "git push"), asked);

    assert!(decide_waiting(&mut reopened, &asked, true).unwrap());
    assert_eq!(pending_approvals(&reopened).unwrap(), []);
    let ask = Ask {
        tool: "shell".into(),
        detail: "git push".into(),
    };
    assert!(matches!(
        request_approval(&mut reopened, &task, &ask).unwrap(),
        Ruled::Allowed
    ));
    assert_ne!(waiting(&mut reopened, &task, "git push").id, asked.id);
}

#[test]
fn a_decision_delivered_to_a_live_agent_is_not_kept() {
    let mut home = home(&scratch("live-approval"));
    let task = started(&mut home);
    let asked = waiting(&mut home, &task, "git push");

    assert!(decide_approval(&mut home, &asked, true).unwrap());

    assert_eq!(pending_approvals(&home).unwrap(), []);
    assert_ne!(waiting(&mut home, &task, "git push").id, asked.id);
}

#[cfg(unix)]
mod recovery {
    use super::*;
    use orbist_domain::{recovery::RecoveryState, tasks::TaskId};
    use orbist_engine::{
        desktop::{self, Journal, RunState, Setup},
        execution::{self, Programs},
    };
    use orbist_fleet::{Durable, ReplicaError};
    use orbist_store::{Change, Record, Scope, Store};
    use std::{fs, os::unix::fs::PermissionsExt, path::Path};

    fn start(data: &Path, programs: &Programs) -> (Coordinator, String) {
        let driver = data.join("claude");
        fs::write(&driver, "#!/bin/sh\necho 2.1.121\n").unwrap();
        fs::set_permissions(driver, fs::Permissions::from_mode(0o755)).unwrap();
        let mut coord = home(data);
        let task = started(&mut coord);
        let setup = Setup { data, programs };
        assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        (coord, task)
    }

    #[test]
    fn four_stalls_admit_queued_work_before_retries() {
        with_run("queued-after-stall", |setup, mut coord, first| {
            let mut tasks = vec![first.to_owned()];
            for request in ["second", "third", "fourth"] {
                tasks.push(submit(&mut coord, request));
            }
            assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 3);
            let next = submit(&mut coord, "fifth");
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            for task in tasks {
                let reason =
                    std::io::Error::new(std::io::ErrorKind::TimedOut, "Stalled: no progress");
                desktop::settle_run(
                    &mut coord,
                    setup,
                    &task,
                    Err(execution::DriveError::Io(reason)),
                )
                .unwrap();
            }
            let orders = desktop::prepare_runs(&mut coord, setup).unwrap();
            assert_eq!(orders[0].task, next);
            assert_eq!(orders.len(), 4);
        });
    }

    #[test]
    fn verified_preset_changes_local_launch_slots() {
        use orbist_protocol::control::{SettingKey, SettingValue};
        orbist_trace::skip!("Exercise local verified edits through launch admission");
        with_run("device-preset", |setup, mut coord, _| {
            let node = coord.identity().node_key.clone();
            let apply = |home: &mut Coordinator, value, base| {
                let edit = home
                    .edit_device(&node, SettingKey::Preset, value, base)
                    .unwrap();
                desktop::install_revision(setup.data, edit.desired, &edit.values).unwrap();
                home.settle_local_settings(edit.desired, None).unwrap();
            };
            apply(&mut coord, SettingValue::Background, 0);
            let second = submit(&mut coord, "second");
            assert_eq!(
                desktop::prepare_runs(&mut coord, setup).unwrap()[0].task,
                second
            );
            let third = submit(&mut coord, "third");
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            apply(&mut coord, SettingValue::Balanced, 1);
            assert_eq!(
                desktop::prepare_runs(&mut coord, setup).unwrap()[0].task,
                third
            );
        });
    }

    #[test]
    fn machine_limit_wins_over_verified_device_cap() {
        use orbist_protocol::control::{SettingKey, SettingValue};
        orbist_trace::skip!("Compare the configured policy, effective row and actual launch hold");
        with_run("device-policy-limit", |setup, mut coord, _| {
            let node = coord.identity().node_key.clone();
            let mut policy = desktop::machine::Policy::default();
            policy.capacity.agents = 1;
            policy.chosen = Some(execution::Preset::Balanced);
            desktop::machine::configure(
                &mut coord,
                setup.data,
                None,
                Some(serde_json::json!(policy)),
            )
            .unwrap();
            let rows = desktop::machine::device_layers(&coord, &node).unwrap();
            assert_eq!(rows["Preset"].value, "Balanced");
            assert_eq!(rows["Preset"].source, "Machine policy");
            assert_eq!(rows["Cap"].value, "1");
            let edit = coord
                .edit_device(&node, SettingKey::Cap, SettingValue::Two, 0)
                .unwrap();
            desktop::install_revision(setup.data, edit.desired, &edit.values).unwrap();
            coord.settle_local_settings(edit.desired, None).unwrap();
            let rows = desktop::machine::device_layers(&coord, &node).unwrap();
            assert_eq!(rows["Cap"].value, "1");
            assert_eq!(rows["Cap"].source, "Machine policy");
            assert_eq!(rows["Cap"].policy_limit.as_deref(), Some("1"));
            submit(&mut coord, "second");
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
        });
    }

    #[test]
    fn configured_agent_slot_blocks_second_launch() {
        with_run("local-slot", |setup, mut coord, _| {
            let machine = coord.identity().node_key.0.clone();
            let mut capacity = execution::Capacity {
                agents: 1,
                ..execution::Capacity::default()
            };
            execution::set_capacity(&mut Journal(&mut coord), &machine, &capacity).unwrap();
            let second = submit(&mut coord, "second");
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            capacity.agents = 2;
            execution::set_capacity(&mut Journal(&mut coord), &machine, &capacity).unwrap();
            assert_eq!(
                desktop::prepare_runs(&mut coord, setup).unwrap()[0].task,
                second
            );
        });
    }

    #[test]
    fn context_hold_survives_restart() {
        with_run("context-held", |setup, mut coord, task| {
            let reason = std::io::Error::other(
                "Context ceiling reached at 100 input tokens. Review before continuing.",
            );
            desktop::settle_run(
                &mut coord,
                setup,
                task,
                Err(execution::DriveError::Io(reason)),
            )
            .unwrap();
            drop(coord);
            let mut coord = reopen(setup);
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            let held = &desktop::runs(&coord).unwrap()[0];
            assert_eq!(held.state, RunState::Failed);
            assert!(held.detail.contains("Context ceiling"));
        });
    }

    fn reopen(setup: Setup<'_>) -> Coordinator {
        let mut coord = home(setup.data);
        desktop::recover_runs(&mut coord, setup).unwrap();
        coord
    }

    fn with_run(name: &str, test: impl FnOnce(Setup<'_>, Coordinator, &str)) {
        let data = scratch(name);
        let programs = Programs::confined(&data, &data);
        let (coord, task) = start(&data, &programs);
        test(
            Setup {
                data: &data,
                programs: &programs,
            },
            coord,
            &task,
        );
    }

    fn attempt(coord: &mut Coordinator, task: &str) -> execution::Interrupted {
        execution::attempts(&Journal(coord))
            .unwrap()
            .into_iter()
            .find(|known| known.task == task)
            .unwrap()
    }

    struct NativeClient;

    impl execution::Client for NativeClient {
        fn started(&self, session: &str) {
            assert_eq!(session, "session-recorded");
        }
        fn allow(&self, _: &Ask) -> bool {
            false
        }
    }

    #[test]
    fn suspension_stays_paused_across_restart() {
        with_run("suspended", |setup, mut coord, task| {
            desktop::settle_run(
                &mut coord,
                setup,
                task,
                Err(execution::DriveError::Suspended),
            )
            .unwrap();
            drop(coord);
            let mut coord = reopen(setup);
            desktop::resume_pools(&mut coord, u64::MAX).unwrap();
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            let run = desktop::runs(&coord)
                .unwrap()
                .into_iter()
                .find(|run| run.task == task)
                .unwrap();
            assert_eq!(run.state, RunState::WaitingOnUser);
            assert!(run.detail.contains("suspended"));
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 0);
        });
    }

    #[test]
    fn recorded_auth_hold_requeues_once_after_restart_and_reset() {
        let data = scratch("native-cutoff");
        orbist_fleet::checkpoint::checkout::configure(data.join("leases"));
        let driver = data.join("claude");
        fs::write(&driver, format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo 2.1.121; exit; fi\nread -r line\nprintf '%s' '{}'\n", include_str!("fixtures/native/claude_signed_out.jsonl"))).unwrap();
        fs::set_permissions(driver, fs::Permissions::from_mode(0o755)).unwrap();
        let programs = Programs::confined(&data, &data);
        let setup = Setup {
            data: &data,
            programs: &programs,
        };
        let mut coord = home(&data);
        let task = started(&mut coord);
        desktop::choose_login(&mut coord, setup, "global", "Pinned:system-claude").unwrap();
        let reset = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 600;
        execution::record_window(
            &mut Journal(&mut coord),
            "system-claude",
            "claude",
            execution::Window {
                observed_at: None,
                name: "daily".into(),
                remaining: 100,
                resets_at: reset,
            },
            reset - 600,
        )
        .unwrap();
        let order = desktop::prepare_runs(&mut coord, setup).unwrap().remove(0);
        let outcome = desktop::drive(&order, &NativeClient);
        assert!(
            matches!(&outcome, Err(execution::DriveError::CutOff(_))),
            "{outcome:?}"
        );
        desktop::note_session(&mut coord, &task, "session-recorded").unwrap();
        desktop::settle_run(&mut coord, setup, &task, outcome).unwrap();
        let held = execution::assignment(&Journal(&mut coord), &task)
            .unwrap()
            .unwrap();
        assert!(held.held && held.cut_off);
        assert_eq!(held.failure.unwrap().cause, execution::Cause::Auth);
        assert_eq!(
            execution::pool_account(&Journal(&mut coord), "system-claude")
                .unwrap()
                .pools["claude"][0]
                .remaining,
            0
        );
        drop(coord);
        let mut coord = reopen(setup);
        desktop::resume_pools(&mut coord, reset - 1).unwrap();
        assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
        assert_eq!(attempt(&mut coord, &task).consecutive_recoveries, 0);
        desktop::resume_pools(&mut coord, reset).unwrap();
        drop(coord);
        let mut coord = reopen(setup);
        desktop::resume_pools(&mut coord, reset + 1).unwrap();
        assert_eq!(attempt(&mut coord, &task).consecutive_recoveries, 1);
        assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
        assert_eq!(
            execution::agent_session(&Journal(&mut coord), &task)
                .unwrap()
                .unwrap()
                .confirmed
                .as_deref(),
            Some("session-recorded")
        );
    }

    fn delivered_prompt(setup: Setup<'_>, order: &desktop::Order) -> String {
        let capture = setup.data.join("prompt.json");
        fs::write(
            setup.data.join("claude"),
            format!(
                r#"#!/bin/sh
if [ "$1" = --version ]; then echo 2.1.121; exit; fi
read -r line
printf '%s' "$line" > '{}'
echo '{{"type":"result","session_id":"session-recorded","result":"done"}}'
"#,
                capture.display()
            ),
        )
        .unwrap();
        desktop::drive(order, &NativeClient).unwrap();
        let sent: serde_json::Value = serde_json::from_slice(&fs::read(capture).unwrap()).unwrap();
        sent["message"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn wake(coord: &mut Coordinator, task: &str, body: &str) {
        Journal(coord)
            .record(&[Change::Put(Record {
                scope: Scope::Engine,
                key: format!("desktop/wake/{}/{task}/update", task.len()),
                updated_at: 0,
                value: body.into(),
            })])
            .unwrap();
    }

    fn completed(coord: &mut Coordinator, setup: Setup<'_>, task: &str) {
        desktop::settle_run(
            coord,
            setup,
            task,
            Ok(execution::Turn {
                session: "session-recorded".into(),
                reply: "previous answer".into(),
                tokens: 0,
            }),
        )
        .unwrap();
    }

    fn switch_to(
        coord: &mut Coordinator,
        setup: Setup<'_>,
        task: &str,
        account: &str,
    ) -> desktop::Order {
        desktop::choose_login(coord, setup, "global", &format!("Pinned:{account}")).unwrap();
        queue_run(coord, task).unwrap();
        desktop::prepare_runs(coord, setup).unwrap().remove(0)
    }

    #[test]
    fn manual_switch_carries_history_but_native_resume_only_sends_updates() {
        for account in ["system-claude", "other"] {
            with_run(account, |setup, mut coord, task| {
                execution::record_login(&mut Journal(&mut coord), "other", "claude").unwrap();
                completed(&mut coord, setup, task);
                wake(&mut coord, task, "new request");
                let order = switch_to(&mut coord, setup, task, account);
                assert_eq!(
                    order.launch().arguments.iter().any(|arg| arg == "--resume"),
                    account == "system-claude"
                );
                let prompt = delivered_prompt(setup, &order);
                if account == "system-claude" {
                    assert!(prompt.ends_with("new request"));
                    assert!(prompt.contains("do not retry or raise limits"));
                    assert!(!prompt.contains("previous answer"));
                } else {
                    assert!(prompt.contains("previous answer"));
                    assert!(prompt.ends_with("new request"));
                }
            });
        }
    }

    #[test]
    fn returning_to_a_provider_rebuilds_context_after_an_intervening_turn() {
        with_run("return-provider", |setup, mut coord, task| {
            completed(&mut coord, setup, task);
            fs::copy(setup.data.join("claude"), setup.data.join("codex")).unwrap();
            let order = switch_to(&mut coord, setup, task, "system-codex");
            assert_eq!(order.launch().program, "codex");
            desktop::settle_run(
                &mut coord,
                setup,
                task,
                Ok(execution::Turn {
                    session: "codex-session".into(),
                    reply: "intervening answer".into(),
                    tokens: 0,
                }),
            )
            .unwrap();
            wake(&mut coord, task, "finish");
            let order = switch_to(&mut coord, setup, task, "system-claude");
            assert!(!order.launch().arguments.iter().any(|arg| arg == "--resume"));
            let prompt = delivered_prompt(setup, &order);
            assert!(prompt.contains("Turn 1: previous answer\nTurn 2: intervening answer\n"));
            assert!(prompt.ends_with("New prompt\nfinish"));
        });
    }

    #[test]
    fn successive_switches_list_each_omission_once() {
        with_run("switch-twice", |setup, mut coord, task| {
            desktop::publish_report(&mut coord, task, &"x".repeat(65_000)).unwrap();
            for (index, account) in ["second", "third"].into_iter().enumerate() {
                completed(&mut coord, setup, task);
                execution::record_login(&mut Journal(&mut coord), account, "claude").unwrap();
                let order = switch_to(&mut coord, setup, task, account);
                let prompt = delivered_prompt(setup, &order);
                assert_eq!(prompt.matches("Original ask").count(), 1);
                assert_eq!(prompt.matches("previous answer").count(), index + 1);
                assert_eq!(prompt.matches("Left out:").count(), 1);
                assert!(prompt.contains("Left out: Turn 1\n"));
            }
        });
    }

    #[test]
    fn switched_history_orders_tied_turns_by_position_and_scrubs_outcomes() {
        with_run("ordered-history", |setup, mut coord, task| {
            let turn = |position: u32, tool: &str| {
                Change::Put(Record {
                    scope: Scope::Engine,
                    key: format!("desktop/turn/{task}/{position:010}"),
                    updated_at: 42,
                    value: serde_json::json!({
                        "message": format!("report {position}\nAuthorization: Bearer hidden"),
                        "calls": [{"tool": tool, "arguments": "private", "failed": false}],
                        "tokens": 0,
                    }),
                })
            };
            Journal(&mut coord)
                .record(&[
                    turn(1, "test"),
                    turn(0, "fetch https://user:secret@host/path"),
                ])
                .unwrap();
            completed(&mut coord, setup, task);
            execution::record_login(&mut Journal(&mut coord), "other", "claude").unwrap();
            let order = switch_to(&mut coord, setup, task, "other");
            let prompt = delivered_prompt(setup, &order);
            assert!(!prompt.contains("secret"));
            assert!(!prompt.contains("private"));
            assert!(!prompt.contains("hidden"));
            assert!(
                prompt.contains("Turn 1: report 0\nAuthorization: [redacted]\nTurn 2: report 1\n")
            );
            assert!(prompt.contains(
                "Outcome 1: fetch https://[masked]@host/path ran\nOutcome 2: test ran\n"
            ));
        });
    }

    #[test]
    fn auto_and_pinned_failover_launch_the_ranked_sibling() {
        for (dir, mode) in [
            ("auto-failover", "Auto"),
            ("pinned-failover", "Pinned:system-claude:failover"),
        ] {
            with_run(dir, |setup, mut coord, task| {
                if mode == "Auto" {
                    completed(&mut coord, setup, task);
                    wake(&mut coord, task, "interrupted follow-up");
                    queue_run(&mut coord, task).unwrap();
                    assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
                }
                execution::record_login(&mut Journal(&mut coord), "other", "claude").unwrap();
                desktop::choose_login(&mut coord, setup, "global", mode).unwrap();
                execution::bind_pool(
                    &mut Journal(&mut coord),
                    task,
                    "system-claude",
                    "claude",
                    mode,
                )
                .unwrap();
                desktop::record_turn(
                    &mut coord,
                    task,
                    &desktop::Turn {
                        message: "old".repeat(22_000),
                        calls: vec![desktop::Call {
                            tool: "build".into(),
                            arguments: "private".into(),
                            failed: true,
                            duration_ms: 0,
                            tokens: 0,
                        }],
                        tokens: 0,
                        duration_ms: 0,
                    },
                )
                .unwrap();
                desktop::publish_report(&mut coord, task, "most recent reply").unwrap();
                let signal = execution::CutOff {
                    cause: execution::Cause::Quota,
                    pool: "claude".into(),
                    resets_at: None,
                };
                desktop::settle_run(
                    &mut coord,
                    setup,
                    task,
                    Err(execution::DriveError::CutOff(signal)),
                )
                .unwrap();
                let order = desktop::prepare_runs(&mut coord, setup).unwrap().remove(0);
                let prompt = delivered_prompt(setup, &order);
                assert!(prompt.contains("publish"));
                assert!(prompt.contains("most recent reply"));
                assert!(prompt.contains("build failed"));
                if mode == "Auto" {
                    assert!(prompt.ends_with("interrupted follow-up"));
                    assert!(prompt.contains("Left out: Turn 2"));
                } else {
                    assert!(prompt.contains("Left out: Turn 1"));
                }
                assert!(!prompt.contains("oldold"));
                assert!(!prompt.contains("private"));
                assert_eq!(desktop::runs(&coord).unwrap()[0].account, "other");
            });
        }
    }

    fn hold_at_cutoff(setup: Setup<'_>, coord: &mut Coordinator, task: &str, mode: &str) {
        desktop::choose_login(coord, setup, "global", mode).unwrap();
        execution::bind_pool(&mut Journal(coord), task, "system-claude", "claude", mode).unwrap();
        let signal = execution::CutOff {
            cause: execution::Cause::RateLimit,
            pool: "claude".into(),
            resets_at: Some(u64::MAX - 1),
        };
        desktop::settle_run(
            coord,
            setup,
            task,
            Err(execution::DriveError::CutOff(signal)),
        )
        .unwrap();
        assert_eq!(
            desktop::runs(coord).unwrap()[0].state,
            RunState::WaitingOnUser
        );
    }

    #[test]
    fn failover_with_only_a_disabled_sibling_explains_the_hold() {
        for mode in ["Auto", "Pinned:system-claude:failover"] {
            with_run("disabled-sibling", |setup, mut coord, task| {
                execution::record_login(&mut Journal(&mut coord), "other", "claude").unwrap();
                execution::set_account_metric(
                    &mut Journal(&mut coord),
                    "other",
                    "enabled",
                    "false",
                )
                .unwrap();
                hold_at_cutoff(setup, &mut coord, task, mode);
                let run = &desktop::runs(&coord).unwrap()[0];
                assert!(run.detail.contains("no eligible sibling"), "{}", run.detail);
                desktop::resume_pools(&mut coord, u64::MAX).unwrap();
                assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
                assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 0);
            });
        }
    }

    #[test]
    fn switching_the_conversation_disarms_the_held_turn_across_restart() {
        with_run("switch-held", |setup, mut coord, task| {
            completed(&mut coord, setup, task);
            wake(&mut coord, task, "interrupted follow-up");
            queue_run(&mut coord, task).unwrap();
            assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
            execution::record_login(&mut Journal(&mut coord), "other", "claude").unwrap();
            hold_at_cutoff(setup, &mut coord, task, "Pinned:system-claude");
            desktop::choose_login(&mut coord, setup, "global", "Pinned:other").unwrap();
            drop(coord);
            let mut coord = reopen(setup);
            desktop::resume_pools(&mut coord, u64::MAX).unwrap();
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 0);
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            assert_eq!(
                desktop::login_mode(&mut coord, "global").unwrap(),
                "Pinned:other"
            );
            wake(&mut coord, task, "latest update");
            queue_run(&mut coord, task).unwrap();
            let order = desktop::prepare_runs(&mut coord, setup).unwrap().remove(0);
            let prompt = delivered_prompt(setup, &order);
            assert!(prompt.ends_with("New prompt\ninterrupted follow-up\n\nlatest update"));
            completed(&mut coord, setup, task);

            execution::record_login(&mut Journal(&mut coord), "third", "claude").unwrap();
            wake(&mut coord, task, "next turn");
            let order = switch_to(&mut coord, setup, task, "third");
            let prompt = delivered_prompt(setup, &order);
            assert!(prompt.ends_with("New prompt\nnext turn"));
            assert!(!prompt.contains("interrupted follow-up"));
            assert!(!prompt.contains("latest update"));
        });
    }

    #[test]
    fn stop_while_held_survives_restart_and_reset() {
        with_run("stop-held", |setup, mut coord, task| {
            hold_at_cutoff(setup, &mut coord, task, "Pinned:system-claude");
            execution::request_stop(&mut Journal(&mut coord), task).unwrap();
            drop(coord);
            let mut coord = reopen(setup);
            desktop::resume_pools(&mut coord, u64::MAX).unwrap();
            assert_eq!(
                attempt(&mut coord, task).recovery_state,
                RecoveryState::Stopped
            );
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 0);
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
        });
    }

    #[test]
    fn crash_loop_requires_review_after_three_recoveries() {
        let data = scratch("crash-loop");
        let programs = Programs::confined(&data, &data);
        let setup = Setup {
            data: &data,
            programs: &programs,
        };
        let (coord, task) = start(&data, &programs);
        drop(coord);
        for count in 1..=3 {
            let mut coord = reopen(setup);
            let known = execution::attempts(&Journal(&mut coord)).unwrap();
            assert_eq!(known[0].consecutive_recoveries, count);
            drop(coord);
            let mut coord = reopen(setup);
            assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        }
        for _ in 0..2 {
            let mut coord = reopen(setup);
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            let run = desktop::runs(&coord).unwrap().remove(0);
            assert_eq!(run.state, RunState::Failed);
            assert!(run.detail.contains("retry"));
            assert_eq!(attempt(&mut coord, &task).consecutive_recoveries, 3);
        }
        let mut coord = reopen(setup);
        queue_run(&mut coord, &task).unwrap();
        assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        assert_eq!(attempt(&mut coord, &task).consecutive_recoveries, 0);
        drop(coord);
        let mut coord = reopen(setup);
        assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        assert_eq!(attempt(&mut coord, &task).consecutive_recoveries, 1);
        desktop::settle_run(
            &mut coord,
            setup,
            &task,
            Ok(execution::Turn {
                session: "restored".into(),
                reply: "done".into(),
                tokens: 0,
            }),
        )
        .unwrap();
        let known = execution::attempts(&Journal(&mut coord)).unwrap();
        assert_eq!(known[0].consecutive_recoveries, 0);
        assert!(known[0].finished);
        drop(coord);
        assert_eq!(
            desktop::runs(&reopen(setup)).unwrap()[0].state,
            RunState::Done
        );
    }

    #[test]
    fn pending_question_holds_until_answer_and_finished_attempt_never_resumes() {
        let data = scratch("crash-question");
        let programs = Programs::confined(&data, &data);
        let setup = Setup {
            data: &data,
            programs: &programs,
        };
        let (mut coord, task) = start(&data, &programs);
        work::block(&mut coord, &task, "which branch?").unwrap();
        drop(coord);
        let mut coord = reopen(setup);
        assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
        desktop::answer(&mut coord, &task, "which branch?", "main").unwrap();
        assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        execution::finish_attempt(&mut Journal(&mut coord), &task).unwrap();
        drop(coord);
        let mut coord = reopen(setup);
        assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
    }

    #[test]
    fn interrupted_approval_waits_for_an_answer_and_stop_survives_a_crash() {
        let data = scratch("crash-approval");
        let programs = Programs::confined(&data, &data);
        let setup = Setup {
            data: &data,
            programs: &programs,
        };
        let (mut coord, task) = start(&data, &programs);
        let asked = waiting(&mut coord, &task, "git push");
        drop(coord);
        let mut coord = reopen(setup);
        assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
        assert_eq!(
            desktop::runs(&coord).unwrap()[0].state,
            RunState::WaitingOnUser
        );
        assert!(decide_waiting(&mut coord, &asked, true).unwrap());
        assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        execution::request_stop(&mut Journal(&mut coord), &task).unwrap();
        drop(coord);
        let mut coord = reopen(setup);
        assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
        assert_eq!(desktop::runs(&coord).unwrap()[0].detail, "Stopped");
        assert_eq!(attempt(&mut coord, &task).consecutive_recoveries, 0);
    }

    #[test]
    fn restart_does_not_interpret_a_missing_request_as_an_answer() {
        with_run("missing-request", |setup, mut coord, task| {
            let mut run = desktop::runs(&coord).unwrap().remove(0);
            run.state = RunState::WaitingOnUser;
            coord
                .commit_with(
                    None,
                    &[Change::Put(Record {
                        scope: Scope::Engine,
                        key: format!("desktop/run/{task}"),
                        updated_at: 0,
                        value: serde_json::to_value(&run).unwrap(),
                    })],
                )
                .unwrap();
            drop(coord);
            let mut coord = reopen(setup);
            assert_eq!(
                desktop::runs(&coord).unwrap()[0].state,
                RunState::WaitingOnUser
            );
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 0);
        });
    }

    #[test]
    fn manual_retry_keeps_the_checkpoint_but_discards_stop_and_budget() {
        with_run("retry-checkpoint", |setup, coord, task| {
            drop(coord);
            let mut coord = reopen(setup);
            assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
            execution::start_attempt(&mut Journal(&mut coord), task).unwrap();
            execution::save_point(&mut Journal(&mut coord), task, "safe").unwrap();
            execution::request_stop(&mut Journal(&mut coord), task).unwrap();
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 1);
            queue_run(&mut coord, task).unwrap();
            drop(coord);
            let mut coord = reopen(setup);
            let known = attempt(&mut coord, task);
            assert_eq!(known.point.as_deref(), Some("safe"));
            assert_eq!(known.consecutive_recoveries, 0);
            assert_eq!(known.recovery_state, RecoveryState::Interrupted);
            assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
            assert_eq!(attempt(&mut coord, task).point, known.point);
        });
    }

    #[test]
    fn legacy_finished_working_run_is_settled_without_relaunch() {
        with_run("old-finish", |setup, mut coord, task| {
            execution::finish_attempt(&mut Journal(&mut coord), task).unwrap();
            drop(coord);
            let mut coord = reopen(setup);
            let run = desktop::runs(&coord).unwrap().remove(0);
            assert_eq!(run.state, RunState::Done);
            assert!(run.detail.contains("reply"));
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
        });
    }

    struct FailRunCommit(Store);

    impl Durable for FailRunCommit {
        fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
            Durable::records(&self.0, scope)
        }

        fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
            let mut puts = changes.iter().filter_map(|change| match change {
                Change::Put(record) => Some(record),
                Change::Delete { .. } => None,
            });
            if puts.clone().any(|record| {
                record.key.starts_with("recovery/task/") && record.value["finished"] == true
            }) {
                assert!(puts.clone().any(|record| {
                    record.key.starts_with("desktop/turn/") && record.value["message"] == "complete"
                }));
                assert!(puts.any(|record| {
                    record.key.starts_with("desktop/run/") && record.value["state"] == "Done"
                }));
                return Err(ReplicaError::Unreplicated);
            }
            if puts.clone().any(|record| {
                record.key.starts_with("desktop/run/") && record.value["state"] == "Waiting"
            }) {
                assert!(puts.any(|record| {
                    record.key.starts_with("recovery/task/")
                        && record.value["consecutive_recoveries"] == 1
                }));
                return Err(ReplicaError::Unreplicated);
            }
            self.0.record(changes)
        }
    }

    #[test]
    fn failed_settlement_commits_neither_reply_nor_finish() {
        with_run("failed-settlement", |setup, coord, task| {
            let identity = coord.identity().clone();
            drop(coord);
            let store = Store::open(&setup.data.join("orbist.redb")).unwrap();
            let mut coord = Coordinator::restore(
                identity,
                ([100, 64, 0, 1], 4100).into(),
                FailRunCommit(store),
            )
            .unwrap();
            let reply = execution::Turn {
                session: "session".into(),
                reply: "complete".into(),
                tokens: 0,
            };
            assert!(matches!(
                desktop::settle_run(&mut coord, setup, task, Ok(reply)),
                Err(ReplicaError::Unreplicated)
            ));
            drop(coord);
            let mut coord = home(setup.data);
            assert_eq!(desktop::runs(&coord).unwrap()[0].state, RunState::Working);
            assert_eq!(desktop::turns(&coord, task).unwrap(), []);
            assert!(!attempt(&mut coord, task).finished);
        });
    }

    #[test]
    fn failed_requeue_leaves_both_budget_and_run_unchanged() {
        with_run("failed-requeue", |setup, coord, task| {
            let identity = coord.identity().clone();
            drop(coord);
            let store = Store::open(&setup.data.join("orbist.redb")).unwrap();
            let mut coord = Coordinator::restore(
                identity,
                ([100, 64, 0, 1], 4100).into(),
                FailRunCommit(store),
            )
            .unwrap();
            assert!(matches!(
                desktop::recover_runs(&mut coord, setup),
                Err(ReplicaError::Unreplicated)
            ));
            drop(coord);
            let mut coord = home(setup.data);
            assert_eq!(desktop::runs(&coord).unwrap()[0].state, RunState::Working);
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 0);
            drop(coord);
            for _ in 0..2 {
                let mut coord = reopen(setup);
                assert_eq!(desktop::runs(&coord).unwrap()[0].state, RunState::Waiting);
                assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 1);
            }
        });
    }

    #[test]
    fn stop_before_recovery_overrides_pending_input() {
        with_run("stop-interrupted", |setup, mut coord, task| {
            waiting(&mut coord, task, "git push");
            work::block(&mut coord, task, "which branch?").unwrap();
            execution::request_stop(&mut Journal(&mut coord), task).unwrap();
            drop(coord);
            let mut coord = reopen(setup);
            assert_eq!(pending_approvals(&coord).unwrap(), []);
            assert_eq!(desktop::runs(&coord).unwrap()[0].detail, "Stopped");
            desktop::answer(&mut coord, task, "which branch?", "main").unwrap();
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 0);
        });
    }

    #[test]
    fn stop_after_requeue_prevents_launch() {
        with_run("stop-requeued", |setup, coord, task| {
            drop(coord);
            let mut coord = reopen(setup);
            assert_eq!(desktop::runs(&coord).unwrap()[0].state, RunState::Waiting);
            execution::request_stop(&mut Journal(&mut coord), task).unwrap();
            drop(coord);
            let mut coord = reopen(setup);
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            assert_eq!(desktop::runs(&coord).unwrap()[0].detail, "Stopped");
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 1);
        });
    }

    #[test]
    fn input_requested_after_requeue_holds_launch_without_a_second_charge() {
        with_run("input-requeued", |setup, coord, task| {
            drop(coord);
            let mut coord = reopen(setup);
            work::block(&mut coord, task, "which branch?").unwrap();
            let asked = waiting(&mut coord, task, "git push");
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            desktop::answer(&mut coord, task, "which branch?", "main").unwrap();
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            assert!(!decide_waiting(&mut coord, &asked, false).unwrap());
            assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 1);
        });
    }

    #[test]
    fn completed_attempt_after_requeue_prevents_launch() {
        with_run("finished-requeued", |setup, coord, task| {
            drop(coord);
            let mut coord = reopen(setup);
            execution::finish_attempt(&mut Journal(&mut coord), task).unwrap();
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            assert!(attempt(&mut coord, task).finished);
        });
    }

    #[test]
    fn launch_refusal_preserves_the_recovery_count() {
        with_run("missing-driver", |setup, coord, task| {
            drop(coord);
            let mut coord = reopen(setup);
            fs::remove_file(setup.data.join("claude")).unwrap();
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            assert_eq!(desktop::runs(&coord).unwrap()[0].state, RunState::Failed);
            let known = attempt(&mut coord, task);
            assert!(!known.finished);
            assert_eq!(known.consecutive_recoveries, 1);
        });
    }

    #[test]
    fn answering_at_the_limit_preserves_the_budget_until_the_next_crash() {
        with_run("approve-at-limit", |setup, mut coord, task| {
            for _ in 0..3 {
                drop(coord);
                coord = reopen(setup);
                assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
            }
            let asked = waiting(&mut coord, task, "git push");
            drop(coord);
            let mut coord = reopen(setup);
            assert_eq!(
                desktop::runs(&coord).unwrap()[0].state,
                RunState::WaitingOnUser
            );
            assert!(decide_waiting(&mut coord, &asked, true).unwrap());
            drop(coord);
            let mut coord = reopen(setup);
            assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 3);
            drop(coord);
            let mut coord = reopen(setup);
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            let run = desktop::runs(&coord).unwrap().remove(0);
            assert_eq!(run.state, RunState::Failed);
            assert!(run.detail.contains("checkpoint") && run.detail.contains("retry"));
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 3);
        });
    }

    #[test]
    fn both_question_and_approval_must_be_answered_in_either_order() {
        for approval_first in [true, false] {
            with_run("two-holds", |setup, mut coord, task| {
                let asked = waiting(&mut coord, task, "git push");
                work::block(&mut coord, task, "which branch?").unwrap();
                for approve in [approval_first, !approval_first] {
                    drop(coord);
                    coord = reopen(setup);
                    assert_eq!(
                        desktop::runs(&coord).unwrap()[0].state,
                        RunState::WaitingOnUser
                    );
                    assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
                    assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 0);
                    if approve {
                        assert!(decide_waiting(&mut coord, &asked, true).unwrap());
                    } else {
                        desktop::answer(&mut coord, task, "which branch?", "main").unwrap();
                    }
                }
                assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 0);
                assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
            });
        }
    }

    #[test]
    fn answering_a_live_run_does_not_requeue_it() {
        with_run("live-answer", |setup, mut coord, task| {
            let before = desktop::runs(&coord).unwrap();
            work::block(&mut coord, task, "which branch?").unwrap();
            desktop::answer(&mut coord, task, "which branch?", "main").unwrap();
            assert_eq!(desktop::runs(&coord).unwrap(), before);
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 0);
        });
    }

    #[test]
    fn finished_task_overrides_working_run_and_pending_input() {
        with_run("finished-working", |setup, mut coord, task| {
            work::block(&mut coord, task, "which branch?").unwrap();
            work::finish_task(&mut coord, &TaskId(task.into()), None).unwrap();
            assert_eq!(desktop::runs(&coord).unwrap()[0].state, RunState::Working);
            drop(coord);
            let mut coord = reopen(setup);
            assert_eq!(desktop::runs(&coord).unwrap()[0].state, RunState::Failed);
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            assert_eq!(attempt(&mut coord, task).consecutive_recoveries, 0);
        });
    }

    #[test]
    fn concurrent_runs_keep_independent_budgets_after_failure() {
        with_run("independent-runs", |setup, mut coord, first| {
            for _ in 0..2 {
                drop(coord);
                coord = reopen(setup);
                assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
            }
            let second = submit(&mut coord, "request-2");
            assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
            drop(coord);
            let mut coord = reopen(setup);
            assert_eq!(attempt(&mut coord, first).consecutive_recoveries, 3);
            assert_eq!(attempt(&mut coord, &second).consecutive_recoveries, 1);
            assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 2);
            desktop::settle_run(&mut coord, setup, &second, Err("driver failed".into())).unwrap();
            drop(coord);
            let mut coord = reopen(setup);
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            assert_eq!(attempt(&mut coord, first).consecutive_recoveries, 3);
            let failed = attempt(&mut coord, &second);
            assert_eq!(failed.consecutive_recoveries, 1);
            assert!(!failed.finished);
        });
    }

    #[test]
    fn saved_holds_and_maximum_counter_cannot_recover() {
        use RecoveryState::{Interrupted, Settled, WaitingOnUser};
        for (state, count) in [(Settled, 1), (WaitingOnUser, 1), (Interrupted, u8::MAX)] {
            with_run("saved-guard", |setup, mut coord, task| {
                let mut known = attempt(&mut coord, task);
                known.recovery_state = state;
                known.consecutive_recoveries = count;
                coord
                    .commit_with(
                        None,
                        &[Change::Put(Record {
                            scope: Scope::Engine,
                            key: format!("recovery/task/{task}"),
                            updated_at: 0,
                            value: serde_json::to_value(&known).unwrap(),
                        })],
                    )
                    .unwrap();
                drop(coord);
                let mut coord = reopen(setup);
                assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
                assert_eq!(attempt(&mut coord, task), known);
                let run = desktop::runs(&coord).unwrap().remove(0);
                if state == WaitingOnUser {
                    assert_eq!(run.state, RunState::WaitingOnUser);
                } else {
                    assert_eq!(run.state, RunState::Failed);
                    assert!(run.detail.contains("retry"));
                }
            });
        }
    }
}
