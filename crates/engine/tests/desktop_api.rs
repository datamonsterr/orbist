#![allow(clippy::unwrap_used)]

mod support;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;

use orbist_domain::{projects::ProjectId, tasks::TaskId};
use orbist_engine::desktop::{
    AccountChange, Author, Call, CostKind, Journal, Proposal, Rule, RuleEvent, Secret, Settings,
    Turn, accounts, answer, approve_proposal, assign, change_account, decisions, dismiss_proposal,
    identity_of, integrations, jobs, members, note_run, pause_runner_rule, pending_proposals,
    projects, propose_runbook, record_decision, record_turn, remove_integration, remove_job,
    remove_rule, remove_secret, rule_runs, rules, run_rules, runbooks, save_identity, save_project,
    save_rule, save_secret, secrets, slots, spends, traces, turns, usage_by_day,
};
use orbist_engine::execution::{
    Authentication, Authority, Harness, Host, Lease, Method, Model, Probe, Request, Scrubber,
    TokenCounts, bar_device, connect, held_reason, perform, permit, policy_revision,
    record_token_usage, refresh_models, select_model, set_price, spend, spend_at,
    spend_reported_at, store_lease,
};
use orbist_engine::work::{self, Integration};
use orbist_fleet::{Device, Identity, Job, SessionError, exchange, register_job};
use orbist_net::{MemoryNetwork, MemoryTransport};
use orbist_policy::{Operation, Permission};
use orbist_protocol::{
    Capture, Command, DeviceKey, NodeKey, PeerIdentity, Refusal, RequestId, Role, TailnetId,
    Timestamp,
};
use orbist_remote::usage::UsageEvent;
use secrecy::SecretString;

use support::{home, scratch};

fn ask(home: &mut orbist_fleet::Coordinator, project: ProjectId, text: &str) -> TaskId {
    let command = Command::Ask {
        request: RequestId(text.to_owned()),
        target: orbist_domain::projects::NavigationTarget::Project(project),
        capture: Capture::Typed(text.to_owned()),
    };
    work::submit(home, "captain", &command)
        .unwrap()
        .unwrap()
        .task
}

fn folder(root: &std::path::Path, name: &str) -> PathBuf {
    let folder = root.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

fn project(home: &mut orbist_fleet::Coordinator, root: &std::path::Path, goal: &str) -> ProjectId {
    let id = work::register(home, &folder(root, "rail"), &[]).unwrap();
    work::finish_setup(home, id).unwrap();
    work::create_project(home, id, goal).unwrap();
    id
}

#[test]
fn a_decision_keeps_the_update_the_view_saw_and_the_answer_across_reconnect() {
    let path = scratch("desktop-decision");
    let mut engine = home(&path);
    let id = project(&mut engine, &path, "Ship");
    let task = ask(&mut engine, id, "Fix login").0;
    work::block(&mut engine, &task, "Which key?").unwrap();

    let stale = answer(&mut engine, &task, "Which door?", "the red one");
    assert_eq!(stale, Err(work::ReplyError::Stale));
    assert_eq!(decisions(&engine).unwrap(), []);

    answer(&mut engine, &task, "Which key?", "the old one").unwrap();
    record_decision(&mut engine, "other", "rev-7", "Approve").unwrap();
    drop(engine);

    let engine = home(&path);
    let seen: Vec<_> = decisions(&engine)
        .unwrap()
        .into_iter()
        .map(|decision| (decision.card, decision.update, decision.answer))
        .collect();
    assert_eq!(
        seen,
        [
            (task.clone(), "Which key?".into(), "the old one".into()),
            ("other".into(), "rev-7".into(), "Approve".into()),
        ]
    );
    assert_eq!(work::resumed(&engine, &task).unwrap(), ["Which key?"]);
}

#[test]
fn projects_keep_their_settings_beside_the_registration() {
    let path = scratch("desktop-projects");
    let mut engine = home(&path);
    let id = project(&mut engine, &path, "Ship the rail");

    let listed = projects(&engine).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].folder, path.join("rail"));
    assert_eq!(listed[0].summary, "Ship the rail");
    assert_eq!(listed[0].settings.name, "rail");
    let legacy = listed[0].settings.appearance.unwrap();
    assert_eq!(legacy, [1, 1]);
    let mut old = serde_json::to_value(&listed[0].settings).unwrap();
    old.as_object_mut().unwrap().remove("appearance");
    assert_eq!(
        serde_json::from_value::<Settings>(old).unwrap().appearance,
        None
    );
    assert_eq!(listed[0].settings.goal, "Ship the rail");

    let settings = Settings {
        name: "Rail".into(),
        goal: "Ship it".into(),
        tags: vec!["work".into()],
        delivery: 2,
        autonomy: 0,
        rigor: 2,
        cost_limit: 1,
        priority: "Normal".into(),
        spec_path: String::new(),
        ask_before_tools: false,
        appearance: Some([1, 4]),
        cap: Some(42),
        grants: vec!["check".into()],
    };
    save_project(&mut engine, id, &settings).unwrap();
    drop(engine);

    let mut engine = home(&path);
    assert_eq!(projects(&engine).unwrap()[0].settings, settings);
    let scope = work::removal_scope(&engine, id).unwrap();
    work::remove_project(&mut engine, id, &scope).unwrap();
    assert_eq!(projects(&engine).unwrap(), []);
}

fn identity(name: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId("team".into()),
        device_name: name.to_owned(),
    }
}

async fn enroll_role(engine: &mut orbist_fleet::Coordinator, name: &str, role: Role) -> NodeKey {
    let network = MemoryNetwork::new();
    let home_address: SocketAddr = ([100, 64, 0, 1], 4100).into();
    let address: SocketAddr = ([100, 64, 0, 9], 4100).into();
    let home_transport: MemoryTransport = network.bind(engine.identity().clone(), home_address);
    let transport = network.bind(identity(name), address);
    let mut device = Device::new(DeviceKey::generate().unwrap(), role);
    let offer = engine
        .issue_offer(name, role, Timestamp(1_000_000))
        .unwrap();
    device.accept_offer(offer);
    let outcome: Result<(), SessionError> = exchange(
        engine,
        &home_transport,
        &mut device,
        &transport,
        Timestamp(10),
    )
    .await;
    outcome.unwrap();
    identity(name).node_key
}

async fn enroll(engine: &mut orbist_fleet::Coordinator, name: &str) -> NodeKey {
    enroll_role(engine, name, Role::Worker).await
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn tasks_are_assigned_only_through_the_dispatch_gate() {
    let path = scratch("desktop-assign");
    let mut engine = home(&path);
    let rail = folder(&path, "rail");
    let id = work::register(&mut engine, &rail, std::slice::from_ref(&rail)).unwrap();
    work::finish_setup(&mut engine, id).unwrap();
    work::create_project(&mut engine, id, "Ship").unwrap();
    let task = ask(&mut engine, id, "Fix login");
    let target = orbist_domain::projects::NavigationTarget::Project(id);

    let local = engine.identity().node_key.clone();
    let held = assign(&mut engine, "captain", id, &task, &local).unwrap();
    assert_eq!(held, work::Dispatched::Held(work::Hold::Unsupported));
    assert!(
        held_reason(&Journal(&mut engine), &task.0)
            .unwrap()
            .is_some()
    );

    let worker = enroll(&mut engine, "mini").await;
    let launched = assign(&mut engine, "captain", id, &task, &worker).unwrap();
    assert!(matches!(launched, work::Dispatched::Launched(_)));
    let listed: Vec<_> = work::tasks(&engine, target)
        .unwrap()
        .into_iter()
        .map(|task| task.input)
        .collect();
    assert_eq!(listed, ["Fix login"]);

    assert!(assign(&mut engine, "captain", id, &TaskId("t99".into()), &worker).is_err());

    let listed = members(&engine).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].node, worker);
    assert_eq!(listed[0].status.role, Role::Worker);
    engine.revoke(&worker).unwrap();
    assert_eq!(members(&engine).unwrap().len(), 0);
}

struct Installed;

impl Host for Installed {
    fn probe(&mut self, _harness: Harness) -> Option<Probe> {
        Some(Probe {
            version: "2".into(),
            methods: vec![Method::Subscription],
        })
    }

    fn authenticate(&mut self, harness: Harness, _method: Method) -> Authentication {
        Authentication::Identity(format!("{harness:?}-team"))
    }
}

#[test]
fn accounts_usage_and_models_are_listed_and_changed() {
    let path = scratch("desktop-accounts");
    let mut engine = home(&path);
    let id = project(&mut engine, &path, "Ship");
    let task = ask(&mut engine, id, "Fix login");
    let scrubber = Scrubber::new([SecretString::from("unused-secret".to_owned())]).unwrap();
    let model = Model {
        name: "claude-sonnet-5-5".into(),
        reasoning: Some("high".into()),
        speed: None,
    };
    {
        let journal = &mut Journal(&mut engine);
        for harness in [Harness::Claude, Harness::Codex] {
            connect(
                journal,
                &mut Installed,
                &scrubber,
                harness,
                Method::Subscription,
            )
            .unwrap();
        }
        refresh_models(journal, Harness::Claude, std::slice::from_ref(&model)).unwrap();
        select_model(journal, "Deep", Harness::Claude, &model).unwrap();
        spend(journal, "Claude-team", &task.0, 40).unwrap();
    }
    assert_eq!(slots(&engine).unwrap()[0].model, model);
    let listed = accounts(&engine).unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].sign_in.identity, "Claude-team");
    assert!(!listed[0].paused);

    change_account(&mut engine, "Claude-team", AccountChange::Pause).unwrap();
    change_account(&mut engine, "Codex-team", AccountChange::FirstMate).unwrap();
    let listed = accounts(&engine).unwrap();
    assert!(listed[0].paused);
    assert!(listed[1].first_mate);
    change_account(&mut engine, "Claude-team", AccountChange::Activate).unwrap();
    assert!(!accounts(&engine).unwrap()[0].paused);
    change_account(&mut engine, "Codex-team", AccountChange::Disconnect).unwrap();
    assert_eq!(accounts(&engine).unwrap().len(), 1);

    let spent = spends(&engine).unwrap();
    assert_eq!(spent.len(), 1);
    assert_eq!(
        (
            spent[0].account.as_str(),
            spent[0].charge.as_str(),
            spent[0].cost
        ),
        ("Claude-team", task.0.as_str(), 40)
    );

    let traced = traces(&mut engine).unwrap();
    assert_eq!(traced.len(), 1);
    assert_eq!(traced[0].task.input, "Fix login");
    assert_eq!(traced[0].tokens, 40);
}

#[test]
fn integrations_runbooks_and_jobs_are_listed_and_removed() {
    let path = scratch("desktop-catalog");
    let mut engine = home(&path);
    let id = project(&mut engine, &path, "Ship");
    let github = Integration {
        name: "github".into(),
        external: true,
        actions: vec!["push".into(), "read".into()],
        ..Integration::default()
    };
    work::configure_integration(&mut engine, &github).unwrap();
    work::enable_action(&mut engine, "github", "push", false).unwrap();
    work::save_runbook(&mut engine, id, "release", "tag, then publish").unwrap();
    work::enable_runbook(&mut engine, id, "release", false).unwrap();
    let job = Job {
        pid: 41,
        identity: Identity {
            started: 1,
            command: "npm run dev".into(),
        },
        scope: "desk".into(),
    };
    register_job(&mut Journal(&mut engine), &job).unwrap();

    let listed = integrations(&engine).unwrap();
    assert_eq!(listed[0].integration, github);
    assert!(listed[0].enabled);
    assert!(listed[0].disabled_actions.contains("push"));
    let books = runbooks(&engine).unwrap();
    assert_eq!(books[0].name, "release");
    assert_eq!(books[0].steps, "tag, then publish");
    assert_eq!((books[0].project, books[0].enabled), (id, false));
    assert_eq!(jobs(&engine).unwrap(), [job]);

    remove_integration(&mut engine, "github").unwrap();
    remove_job(&mut engine, "desk", 41).unwrap();
    assert_eq!(integrations(&engine).unwrap().len(), 0);
    assert_eq!(jobs(&engine).unwrap(), []);
}

#[test]
fn secrets_are_references_and_rules_survive_a_restart() {
    let path = scratch("desktop-rules");
    let mut engine = home(&path);
    let secret = Secret {
        name: "DEPLOY_KEY".into(),
        use_note: "Deploys".into(),
        protected: true,
    };
    save_secret(&mut engine, &secret).unwrap();
    let rule = Rule {
        id: 0,
        name: "Standup".into(),
        project: None,
        when: "every day at 09:00".into(),
        what: "write the notes.".into(),
        only_if: String::new(),
        minutes: 5,
        zone: "UTC".into(),
        approved: None,
    };
    let saved = save_rule(&mut engine, &rule).unwrap();
    save_rule(
        &mut engine,
        &Rule {
            id: saved,
            approved: Some(rule.declared()),
            ..rule.clone()
        },
    )
    .unwrap();
    drop(engine);

    let mut engine = home(&path);
    assert_eq!(secrets(&engine).unwrap(), [secret]);
    let kept = rules(&engine).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].approved, Some(rule.declared()));
    remove_secret(&mut engine, "DEPLOY_KEY").unwrap();
    remove_rule(&mut engine, saved).unwrap();
    assert_eq!(secrets(&engine).unwrap(), []);
    assert_eq!(rules(&engine).unwrap(), []);
}

#[test]
fn usage_carries_time_and_price_by_day_and_task() {
    let path = scratch("desktop-priced-usage");
    let mut engine = home(&path);
    let day = 86_400_000;
    set_price(&mut Journal(&mut engine), "pro", 4_000_000).unwrap();
    spend_at(&mut Journal(&mut engine), "pro", "t1", 500_000, 10).unwrap();
    spend_at(&mut Journal(&mut engine), "pro", "t2", 250_000, day + 10).unwrap();
    set_price(&mut Journal(&mut engine), "pro", 8_000_000).unwrap();
    spend_at(&mut Journal(&mut engine), "free", "t1", 100, day + 20).unwrap();

    let priced: Vec<_> = spends(&engine)
        .unwrap()
        .into_iter()
        .map(|spend| (spend.charge, spend.account, spend.at, spend.money))
        .collect();
    assert_eq!(
        priced,
        [
            ("t1".to_owned(), "free".to_owned(), Some(day + 20), None),
            ("t1".to_owned(), "pro".to_owned(), Some(10), Some(2_000_000)),
            (
                "t2".to_owned(),
                "pro".to_owned(),
                Some(day + 10),
                Some(1_000_000)
            ),
        ]
    );
    let days: Vec<_> = usage_by_day(&engine)
        .unwrap()
        .into_iter()
        .map(|used| (used.day, used.tokens, used.money))
        .collect();
    assert_eq!(
        days,
        [(0, 500_000, Some(2_000_000)), (1, 250_100, Some(1_000_000))]
    );
}

fn confirm_usage(engine: &mut orbist_fleet::Coordinator, id: &str) {
    struct LocalAuthority(PeerIdentity);

    impl Authority for LocalAuthority {
        fn identity(&self) -> &PeerIdentity {
            &self.0
        }

        fn confirms(&self, peer: &PeerIdentity) -> Result<(), Refusal> {
            if peer == &self.0 {
                Ok(())
            } else {
                Err(Refusal::NotEnrolled)
            }
        }

        fn now(&self) -> Timestamp {
            Timestamp(0)
        }
    }

    let authority = LocalAuthority(engine.identity().clone());
    let action = "model.call";
    permit(&mut Journal(engine), action, Permission::Allow).unwrap();
    let revision = policy_revision(&Journal(engine), action).unwrap();
    let peer = authority.identity().clone();
    let operation = Operation {
        actor: "worker".into(),
        project: "global".into(),
        task: id.into(),
        attempt: "1".into(),
        step: id.into(),
        pin: peer.node_key.0.clone(),
        selection: "local".into(),
        action: action.into(),
        command_revision: 1,
        inputs: BTreeMap::new(),
        data_version: "1".into(),
        scope: id.into(),
        destination: "provider".into(),
        policy_revision: revision,
        config_revision: 1,
        secrets: BTreeMap::new(),
    };
    let request = Request {
        effect: id,
        operation: &operation,
        peer: &peer,
        now: 0,
    };
    perform(&mut Journal(engine), &authority, &request, || {
        "ok".to_owned()
    })
    .unwrap();
}

#[test]
fn usage_keeps_reported_and_estimated_costs_separate() {
    let path = scratch("desktop-reported-vs-estimated");
    let mut engine = home(&path);
    let day = 86_400_000;

    confirm_usage(&mut engine, "eff-reported");
    confirm_usage(&mut engine, "eff-estimated");

    let tokens = TokenCounts {
        input_tokens: 1_000,
        output_tokens: 200,
        ..TokenCounts::default()
    };
    assert!(
        record_token_usage(
            &mut Journal(&mut engine),
            "pro",
            "eff-reported",
            &UsageEvent {
                tokens: Some(tokens),
                reported_cost_pico: Some(1_250_000_000_000),
                estimated_cost_pico: Some(9_990_000_000_000),
            },
            10,
        )
        .unwrap()
    );
    assert!(
        record_token_usage(
            &mut Journal(&mut engine),
            "budget",
            "eff-estimated",
            &UsageEvent {
                tokens: Some(tokens),
                reported_cost_pico: None,
                estimated_cost_pico: Some(400_000_000_000),
            },
            20,
        )
        .unwrap()
    );
    set_price(&mut Journal(&mut engine), "priced", 4_000_000).unwrap();
    spend_at(&mut Journal(&mut engine), "priced", "t-priced", 500_000, 30).unwrap();
    spend_reported_at(
        &mut Journal(&mut engine),
        "direct",
        "t-direct",
        250_000,
        750_000,
        day + 10,
    )
    .unwrap();
    spend_at(&mut Journal(&mut engine), "free", "t-free", 100, 40).unwrap();

    let recorded: Vec<_> = spends(&engine)
        .unwrap()
        .into_iter()
        .map(|spend| (spend.charge, spend.money, spend.cost_kind))
        .collect();
    assert_eq!(
        recorded,
        [
            (
                "eff-estimated".to_owned(),
                Some(400_000),
                Some(CostKind::Estimated)
            ),
            (
                "t-direct".to_owned(),
                Some(750_000),
                Some(CostKind::Reported)
            ),
            ("t-free".to_owned(), None, None),
            (
                "t-priced".to_owned(),
                Some(2_000_000),
                Some(CostKind::Estimated)
            ),
            (
                "eff-reported".to_owned(),
                Some(1_250_000),
                Some(CostKind::Reported)
            ),
        ]
    );

    let days: Vec<_> = usage_by_day(&engine)
        .unwrap()
        .into_iter()
        .map(|used| (used.day, used.reported_money, used.estimated_money))
        .collect();
    assert_eq!(
        days,
        [
            (0, Some(1_250_000), Some(2_400_000)),
            (1, Some(750_000), None),
        ]
    );
}

#[test]
fn approved_rules_run_on_time_and_on_events_once() {
    let path = scratch("desktop-rule-runner");
    let mut engine = home(&path);
    let monday = 1_767_571_200_000;
    let hour = 3_600_000;
    let day = 24 * hour;
    let rule = |name: &str, when: &str, approved: bool| Rule {
        id: 0,
        name: name.to_owned(),
        project: None,
        when: when.to_owned(),
        what: format!("Do {name}"),
        only_if: String::new(),
        minutes: 8 * 60 + 30,
        zone: "Europe/Berlin".to_owned(),
        approved: approved.then(|| format!("When {when}, Do {name}")),
    };
    let morning = save_rule(&mut engine, &rule("review", "every day at 08:30", true)).unwrap();
    let unsupported = rule(
        "review\nRequires: ask, missing-action",
        "every day at 08:30",
        true,
    );
    let blocked = save_rule(&mut engine, &unsupported).unwrap();
    save_rule(&mut engine, &rule("friday", "every Friday at 08:30", true)).unwrap();
    let reply = save_rule(&mut engine, &rule("reply", "a customer writes", true)).unwrap();
    save_rule(&mut engine, &rule("draft", "every day at 08:30", false)).unwrap();
    let ran = |engine: &mut orbist_fleet::Coordinator, now: u64, events: &[RuleEvent]| {
        run_rules(engine, now, events)
            .unwrap()
            .into_iter()
            .map(|run| (run.rule, run.at))
            .collect::<Vec<_>>()
    };

    assert_eq!(ran(&mut engine, monday, &[]), []);
    assert_eq!(ran(&mut engine, monday + 7 * hour, &[]), []);
    let first = monday + 7 * hour + hour / 2;
    assert_eq!(ran(&mut engine, first + 1, &[]), [(morning, first)]);
    drop(engine);
    let mut engine = home(&path);
    assert_eq!(ran(&mut engine, first + 2, &[]), []);

    pause_runner_rule(&mut engine, morning, true).unwrap();
    assert_eq!(ran(&mut engine, first + day, &[]), []);
    pause_runner_rule(&mut engine, morning, false).unwrap();
    assert_eq!(ran(&mut engine, first + day + 1, &[]), []);
    assert_eq!(
        ran(&mut engine, first + 2 * day, &[]),
        [(morning, first + 2 * day)]
    );

    let written = [RuleEvent {
        name: "a customer writes".to_owned(),
        id: "mail-1".to_owned(),
    }];
    let later = first + 2 * day + 1;
    assert_eq!(ran(&mut engine, later, &written), [(reply, later)]);
    assert_eq!(ran(&mut engine, later + 1, &written), []);

    assert_eq!(rule_runs(&engine, blocked).unwrap(), []);
    note_run(&mut engine, morning, first, "nothing landed").unwrap();
    let history: Vec<_> = rule_runs(&engine, morning)
        .unwrap()
        .into_iter()
        .map(|run| (run.at, run.note, run.task.is_some()))
        .collect();
    assert_eq!(
        history,
        [
            (first, Some("nothing landed".to_owned()), true),
            (
                first + 2 * day,
                Some("Scheduled by approved automation".to_owned()),
                true
            ),
        ]
    );
}

#[test]
fn probing_records_the_status_of_each_configured_integration() {
    let path = scratch("desktop-probe");
    let mut engine = home(&path);
    for name in ["github", "mail", "off"] {
        let integration = Integration {
            name: name.into(),
            external: true,
            actions: Vec::new(),
            ..Integration::default()
        };
        work::configure_integration(&mut engine, &integration).unwrap();
    }
    work::enable_integration(&mut engine, "off", false).unwrap();
    work::probe_integrations(&mut engine, &|name: &str| name == "github", 7).unwrap();
    drop(engine);

    let engine = home(&path);
    let seen: Vec<_> = work::integration_statuses(&engine)
        .unwrap()
        .into_iter()
        .map(|status| (status.name, status.health, status.at))
        .collect();
    assert_eq!(
        seen,
        [
            ("github".to_owned(), work::Health::Ready, 7),
            ("mail".to_owned(), work::Health::Unreachable, 7),
            ("off".to_owned(), work::Health::Disabled, 7),
        ]
    );
}

#[test]
fn identity_proposals_and_turns_are_recorded_for_the_views() {
    let path = scratch("desktop-records");
    let mut engine = home(&path);
    let id = project(&mut engine, &path, "Ship");
    let author = Author {
        name: "Ada".into(),
        email: "ada@example.invalid".into(),
    };
    save_identity(&mut engine, &author).unwrap();
    let proposal = Proposal {
        project: id,
        name: "release".into(),
        steps: "tag, then publish".into(),
    };
    propose_runbook(&mut engine, &proposal).unwrap();
    let turn = Turn {
        message: "Read the failing test".into(),
        tokens: 900,
        duration_ms: 1200,
        calls: vec![Call {
            tool: "read".into(),
            arguments: "tests/a.rs".into(),
            failed: false,
            duration_ms: 450,
            tokens: 300,
        }],
    };
    record_turn(&mut engine, "t1", &turn).unwrap();
    record_turn(&mut engine, "t1", &turn).unwrap();
    drop(engine);

    let mut engine = home(&path);
    assert_eq!(identity_of(&engine).unwrap(), Some(author));
    assert_eq!(turns(&engine, "t1").unwrap(), [turn.clone(), turn]);
    assert_eq!(pending_proposals(&engine).unwrap(), [proposal]);
    approve_proposal(&mut engine, "release", Some("tag, sign, publish")).unwrap();
    assert_eq!(pending_proposals(&engine).unwrap(), []);
    assert_eq!(runbooks(&engine).unwrap()[0].steps, "tag, sign, publish");
    propose_runbook(
        &mut engine,
        &Proposal {
            project: id,
            name: "cleanup".into(),
            steps: "delete branches".into(),
        },
    )
    .unwrap();
    dismiss_proposal(&mut engine, "cleanup").unwrap();
    assert_eq!(pending_proposals(&engine).unwrap(), []);
    assert_eq!(runbooks(&engine).unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn outside_intake_replays_refusal_after_rule_enabled() {
    use orbist_domain::projects::NavigationTarget;

    let path = scratch("intake-refusal");
    let mut engine = home(&path);
    enroll(&mut engine, "forge").await;
    let source = identity("forge");
    let target = NavigationTarget::Project(ProjectId(1));
    let event = work::OutsideEvent {
        id: "42",
        kind: "issue",
        target,
        text: "original",
    };
    assert!(!work::receive_event(&mut engine, &source, &event).unwrap());
    drop(engine);

    let mut engine = home(&path);
    work::set_intake_rule(&mut engine, target, event.kind).unwrap();
    let replay = work::OutsideEvent {
        text: "changed",
        ..event
    };
    assert!(!work::receive_event(&mut engine, &source, &replay).unwrap());
    assert_eq!(work::tasks(&engine, target).unwrap(), []);
    let fresh = work::OutsideEvent { id: "43", ..event };
    assert!(work::receive_event(&mut engine, &source, &fresh).unwrap());
}

#[tokio::test(start_paused = true)]
async fn outside_intake_retries_an_interrupted_commit() {
    use orbist_domain::projects::NavigationTarget;
    use orbist_fleet::{Coordinator, Durable, ReplicaError};
    use orbist_store::{Change, Record, Scope, Store};

    struct Interrupt(Store, bool);
    impl Durable for Interrupt {
        fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
            Ok(self.0.records(scope)?)
        }

        fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
            let contains = |prefix: &str| {
                changes
                    .iter()
                    .any(|change| matches!(change, Change::Put(row) if row.key.starts_with(prefix)))
            };
            if !self.1 && contains("task/") {
                assert!(contains("intake-origin/"));
                self.1 = true;
                return Err(ReplicaError::Unreplicated);
            }
            self.0.record(changes)
        }
    }

    let source = identity("forge");
    let target = NavigationTarget::Project(ProjectId(1));
    let event = work::OutsideEvent {
        id: "42",
        kind: "issue",
        target,
        text: "original",
    };
    for restart in [false, true] {
        let path = scratch(&format!("intake-{restart}"));
        let store = Store::open(&path.join("orbist.redb")).unwrap();
        let mut engine = Coordinator::restore(
            identity("home"),
            ([100, 64, 0, 1], 4100).into(),
            Interrupt(store, false),
        )
        .unwrap();
        enroll(&mut engine, "forge").await;
        let other = NavigationTarget::Project(ProjectId(2));
        work::set_intake_rule(&mut engine, target, event.kind).unwrap();
        work::set_intake_rule(&mut engine, other, event.kind).unwrap();
        assert!(matches!(
            work::receive_event(&mut engine, &source, &event),
            Err(work::OutsideError::Journal(_))
        ));
        if restart {
            drop(engine);
            engine = home(&path);
        }
        assert_eq!(work::tasks(&engine, target).unwrap(), []);
        for target in [target, other] {
            let delivery = work::OutsideEvent { target, ..event };
            assert!(work::receive_event(&mut engine, &source, &delivery).unwrap());
            assert!(work::receive_event(&mut engine, &source, &delivery).unwrap());
            assert_eq!(work::tasks(&engine, target).unwrap().len(), 1);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn outside_intake_processes_the_durable_inbox_once() {
    use orbist_cloud::{Delivery, Id, Ledger, Month};
    use orbist_domain::projects::NavigationTarget;

    let path = scratch("intake-inbox");
    let mut engine = home(&path);
    enroll(&mut engine, "forge").await;
    let target = NavigationTarget::Project(ProjectId(1));
    work::set_intake_rule(&mut engine, target, "issue").unwrap();
    drop(engine);

    let inbox = path.join("inbox");
    let ledger = Ledger::open(&inbox).unwrap();
    let month = Month::new(2026, 12).unwrap();
    let notice = Delivery::sign(
        Id::new(1).unwrap(),
        Id::new(42).unwrap(),
        b"repair",
        [4; 32],
    )
    .unwrap();
    assert!(ledger.receive(&notice, &[4; 32], month).unwrap());
    assert!(!ledger.receive(&notice, &[4; 32], month).unwrap());
    drop(ledger);

    for acknowledge in [false, true] {
        let ledger = Ledger::open(&inbox).unwrap();
        let mut engine = home(&path);
        let pending = ledger.pending().unwrap();
        assert_eq!(pending.len(), 1);
        for (origin, id, payload) in pending {
            let event = work::OutsideEvent {
                id: &id.get().to_string(),
                kind: "issue",
                target,
                text: std::str::from_utf8(&payload).unwrap(),
            };
            assert!(work::receive_event(&mut engine, &identity("forge"), &event).unwrap());
            if acknowledge {
                ledger.finish(origin, id, b"accepted").unwrap();
            }
        }
        assert_eq!(work::tasks(&engine, target).unwrap().len(), 1);
    }
    assert_eq!(Ledger::open(&inbox).unwrap().pending().unwrap(), []);
}

#[tokio::test(start_paused = true)]
async fn outside_intake_replays_legacy_tasks_only_in_their_project() {
    use orbist_domain::projects::NavigationTarget;
    use orbist_store::{Change, Record, Scope};

    let path = scratch("intake-legacy");
    let mut engine = home(&path);
    enroll(&mut engine, "forge").await;
    let task = ask(&mut engine, ProjectId(1), "legacy");
    engine
        .commit_with(
            None,
            &[Change::Put(Record {
                scope: Scope::Engine,
                key: format!("intake-event/{}", task.0),
                updated_at: 0,
                value: true.into(),
            })],
        )
        .unwrap();
    for project in [1, 2] {
        let target = NavigationTarget::Project(ProjectId(project));
        if project == 2 {
            work::set_intake_rule(&mut engine, target, "issue").unwrap();
        }
        let event = work::OutsideEvent {
            id: &task.0,
            kind: "issue",
            target,
            text: "new",
        };
        for _ in 0..2 {
            assert!(work::receive_event(&mut engine, &identity("forge"), &event).unwrap());
        }
        let tasks = work::tasks(&engine, target).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].input, if project == 1 { "legacy" } else { "new" });
    }
}

struct ConfiguredHost {
    version: String,
    method: Method,
    identity: String,
}

impl Host for ConfiguredHost {
    fn probe(&mut self, _harness: Harness) -> Option<Probe> {
        Some(Probe {
            version: self.version.clone(),
            methods: vec![self.method],
        })
    }

    fn authenticate(&mut self, _harness: Harness, _method: Method) -> Authentication {
        Authentication::Identity(self.identity.clone())
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn accounts_report_holder_eligible_machines_methods_and_masked_labels() {
    let path = scratch("desktop-accounts-placement");
    let mut engine = home(&path);
    let worker = enroll(&mut engine, "mini").await;
    enroll_role(&mut engine, "phone", Role::Phone).await;
    seed_accounts(&mut engine, &worker);
    let listed = accounts(&engine).unwrap();
    let claude = listed
        .iter()
        .find(|account| account.sign_in.harness == Harness::Claude)
        .unwrap();
    assert_eq!(claude.label, "claude-1");
    assert_eq!(claude.cli_version, None);
    assert_eq!(claude.holder, None);
    assert_eq!(claude.machines, ["home", "mini"]);

    let codex = listed
        .iter()
        .find(|account| account.sign_in.harness == Harness::Codex)
        .unwrap();
    assert_eq!(codex.sign_in.method, Method::Key);
    assert!(codex.label.starts_with("•••• "));
    assert!(!codex.label.contains("secret-4242"));
    assert_eq!(codex.cli_version.as_deref(), Some("2.1.0"));
    assert_eq!(codex.holder.as_deref(), Some("mini"));
    assert_eq!(codex.machines, ["home", "mini"]);

    let pi = listed
        .iter()
        .find(|account| account.sign_in.harness == Harness::Pi)
        .unwrap();
    assert_eq!(pi.sign_in.method, Method::CustomEndpoint);
    assert_eq!(pi.label, "https://[masked]@models.example.invalid/v1");
    assert!(!pi.label.contains("pass"));
    assert_eq!(pi.cli_version, None);
    assert_eq!(pi.holder.as_deref(), Some("mini"));
    assert_eq!(pi.machines, ["mini"]);

    bar_device(&mut Journal(&mut engine), &worker.0).unwrap();
    let after_bar = accounts(&engine).unwrap();
    let claude_after = after_bar
        .iter()
        .find(|account| account.sign_in.harness == Harness::Claude)
        .unwrap();
    assert_eq!(claude_after.machines, ["home"]);
    let pi_after = after_bar
        .iter()
        .find(|account| account.sign_in.harness == Harness::Pi)
        .unwrap();
    assert_eq!(pi_after.machines, Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn refresh_account_versions_retries_unknown_probes_and_persists_recovery() {
    use std::os::unix::fs::PermissionsExt;

    use orbist_engine::{desktop::refresh_account_versions, execution::Programs};

    let path = scratch("desktop-refresh-versions");
    let mut engine = home(&path);
    let scrubber = Scrubber::new([]).unwrap();
    let mut host = ConfiguredHost {
        version: String::new(),
        method: Method::Subscription,
        identity: "codex-1".into(),
    };
    connect(
        &mut Journal(&mut engine),
        &mut host,
        &scrubber,
        Harness::Codex,
        Method::Subscription,
    )
    .unwrap();

    let bin = path.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let marker = path.join("probe-once");
    let script = bin.join("codex");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nif [ ! -f '{}' ]; then\n  : > '{}'\n  exit 1\nfi\necho 'codex 2.5.0'\n",
            marker.display(),
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let programs = Programs::confined(&bin, &path);
    assert!(!refresh_account_versions(&mut engine, &programs).unwrap());
    assert_eq!(accounts(&engine).unwrap()[0].cli_version, None);

    assert!(refresh_account_versions(&mut engine, &programs).unwrap());
    assert_eq!(
        accounts(&engine).unwrap()[0].cli_version.as_deref(),
        Some("codex 2.5.0")
    );
    assert!(!refresh_account_versions(&mut engine, &programs).unwrap());
}

fn seed_accounts(engine: &mut orbist_fleet::Coordinator, worker: &NodeKey) {
    let scrubber = Scrubber::new([]).unwrap();

    {
        let journal = &mut Journal(engine);
        let mut unassigned = ConfiguredHost {
            version: String::new(),
            method: Method::Subscription,
            identity: "claude-1".into(),
        };
        connect(
            journal,
            &mut unassigned,
            &scrubber,
            Harness::Claude,
            Method::Subscription,
        )
        .unwrap();

        let mut keyed = ConfiguredHost {
            version: "2.1.0".into(),
            method: Method::Key,
            identity: "sk-proj-secret-4242".into(),
        };
        connect(journal, &mut keyed, &scrubber, Harness::Codex, Method::Key).unwrap();
        store_lease(
            journal,
            &Lease {
                account: "sk-proj-secret-4242".into(),
                holder: worker.0.clone(),
                epoch: 1,
                bound: false,
                refreshing: false,
            },
        )
        .unwrap();

        let mut custom = ConfiguredHost {
            version: "unknown".into(),
            method: Method::CustomEndpoint,
            identity: "https://user:pass@models.example.invalid/v1".into(),
        };
        let saved = connect(
            journal,
            &mut custom,
            &scrubber,
            Harness::Pi,
            Method::CustomEndpoint,
        )
        .unwrap();
        store_lease(
            journal,
            &Lease {
                account: saved.identity,
                holder: worker.0.clone(),
                epoch: 1,
                bound: true,
                refreshing: false,
            },
        )
        .unwrap();
    }
}
