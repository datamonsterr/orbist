#![allow(clippy::unwrap_used, clippy::panic)]

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
};

use orbist_domain::{split_task_key, tasks::TaskId};
use orbist_engine::execution::{
    Adapter, BindError, Binding as LaunchBinding, Blocked, Candidate, Found, Harness, Journey,
    Judge, Launch, Machine, Model, Offer, Receipt, RecordingError, Selection, Station, Withdrawal,
    compare, intend, recorded, refresh_models, route, routed, select_model, set_selection, start,
    unreconciled, withdraw_account,
};
use orbist_engine::work::{Attached, Binding, bind_worktree, checkpoint_turn, follow_worktree};
use orbist_fleet::Coordinator;
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use orbist_store::Store;
use serde_json::{Value, json};
use tempfile::TempDir;

const INPUTS: &str = include_str!("../../../parity/split-task-key/inputs.jsonl");
const CASES: &str = include_str!("../../../parity/split-task-key/cases.jsonl");

fn split(key: &str) -> Value {
    json!(
        split_task_key(key)
            .map(|parts| json!({ "project": parts.project, "number": parts.number }))
    )
}

fn existing(arguments: &Value) -> Value {
    arguments[0].as_str().map_or(Value::Null, split)
}

fn trimming(arguments: &Value) -> Value {
    arguments[0]
        .as_str()
        .map_or(Value::Null, |key| split(key.trim()))
}

fn unquoting(arguments: &Value) -> Value {
    arguments[0].as_str().map_or(Value::Null, |key| {
        let padded = key
            .strip_prefix(' ')
            .and_then(|rest| rest.strip_suffix(' '));
        split(padded.unwrap_or(key))
    })
}

fn candidate<'a>(name: &'a str, size: usize, run: &'a dyn Fn(&Value) -> Value) -> Candidate<'a> {
    Candidate { name, size, run }
}

#[test]
fn compare_minimal_slice() {
    let candidates = [
        candidate("trimming", 2, &trimming),
        candidate("unquoting", 3, &unquoting),
        candidate("existing", 1, &existing),
    ];
    let mut journeys = recorded(INPUTS, CASES).unwrap();
    assert_eq!(compare(&journeys, &candidates).kept, Some("existing"));

    journeys.push(Journey {
        arguments: json!([" AB-1 "]),
        expected: json!({ "project": "AB", "number": "-1" }),
    });
    let comparison = compare(&journeys, &candidates);
    assert_eq!(comparison.kept, Some("unquoting"));
    let added = journeys.len();
    let gaps = |name: &str| -> Vec<usize> {
        comparison
            .gaps
            .iter()
            .filter(|gap| gap.candidate == name)
            .map(|gap| gap.row)
            .collect()
    };
    assert_eq!(gaps("existing"), [added]);
    let padded: Vec<_> = journeys[..added - 1]
        .iter()
        .zip(1..)
        .filter(|(journey, _)| {
            journey.arguments[0]
                .as_str()
                .is_some_and(|key| key != key.trim() && split(key.trim()) != Value::Null)
        })
        .map(|(_, row)| row)
        .collect();
    assert_eq!(padded.len(), 2);
    assert_eq!(gaps("trimming"), padded);
}

#[test]
fn replay_pinned_typescript() {
    let journeys = recorded(INPUTS, CASES).unwrap();
    assert_eq!(journeys.len(), INPUTS.lines().count());
    assert!(journeys.len() > 1);
    assert_eq!(journeys, recorded(INPUTS, CASES).unwrap());

    let port = candidate("port", 1, &existing);
    let comparison = compare(&journeys, &[port]);
    assert_eq!(comparison.gaps, []);

    let lossy = |_: &Value| Value::Null;
    let broken = candidate("lossy", 1, &lossy);
    let comparison = compare(&journeys, &[broken]);
    assert_eq!(comparison.kept, None);
    let difference = &comparison.gaps[0];
    assert_eq!(difference.expected, journeys[difference.row - 1].expected);
    assert_eq!(difference.actual, Value::Null);

    let reordered: Vec<_> = CASES.lines().rev().collect();
    assert!(matches!(
        recorded(INPUTS, &reordered.join("\n")),
        Err(RecordingError::Diverged(1))
    ));
    assert!(matches!(recorded(INPUTS, ""), Err(RecordingError::Missing)));
}

fn git(directory: &Path, arguments: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .status()
        .unwrap();
    assert!(status.success(), "{arguments:?}");
}

#[test]
fn compare_orca_sessions() {
    let root = TempDir::new().unwrap();
    let repository = root.path().join("repository");
    std::fs::create_dir(&repository).unwrap();
    git(&repository, &["init", "-q"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "base"],
    );
    let original = root.path().join("alpha");
    let moved = root.path().join("beta");
    git(
        &repository,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            original.to_str().unwrap(),
        ],
    );
    let original = original.canonicalize().unwrap();

    let mut journal = Store::open(&root.path().join("orbist.redb")).unwrap();
    let task = TaskId("t".to_owned());
    bind_worktree(&original, "n1").unwrap();
    let binding = Binding {
        nonce: "n1".into(),
        account: "personal".into(),
        session: "s1".into(),
        workspace: original.to_str().unwrap().into(),
        generation: 1,
    };
    checkpoint_turn(&mut journal, &task, &binding, "draft").unwrap();

    git(&repository, &["worktree", "move", "alpha", "../beta"]);
    assert_eq!(
        follow_worktree(&mut journal, &task, &repository).unwrap(),
        Attached::Warm(vec!["draft".into()])
    );

    git(&repository, &["worktree", "remove", "../beta"]);
    let gap = |reason: &str| Attached::Gap(vec![reason.into(), "reconstruct".into()]);
    assert_eq!(
        follow_worktree(&mut journal, &task, &repository).unwrap(),
        gap("worktree removed")
    );

    git(
        &repository,
        &["worktree", "add", "-q", "--detach", moved.to_str().unwrap()],
    );
    assert_eq!(
        follow_worktree(&mut journal, &task, &repository).unwrap(),
        gap("worktree removed")
    );
}

struct FirstChoice;

impl Judge for FirstChoice {
    fn choose(&mut self, _subject: &str, choices: &[&str]) -> Option<String> {
        choices.first().map(|choice| (*choice).to_owned())
    }
}

#[test]
fn refuse_unavailable_tuple() {
    let folder = TempDir::new().unwrap();
    let home = Coordinator::new(
        PeerIdentity {
            node_key: NodeKey("node-home".into()),
            tailnet_id: TailnetId("team".into()),
            device_name: "home".into(),
        },
        ([100, 64, 0, 1], 4100).into(),
    );
    let mut journal = Store::open(&folder.path().join("orbist.redb")).unwrap();
    let large = Model {
        name: "large".into(),
        reasoning: None,
        speed: None,
    };
    refresh_models(&mut journal, Harness::Claude, std::slice::from_ref(&large)).unwrap();
    select_model(&mut journal, "pro", Harness::Claude, &large).unwrap();
    let chosen = Selection {
        machine: "left".into(),
        account: "pro".into(),
        model: "large".into(),
    };
    set_selection(&mut journal, "t", &chosen).unwrap();
    let peer = home.identity().clone();
    let station = |id: &'static str| Station {
        machine: Machine {
            id,
            grants: BTreeSet::new(),
            signed_in: BTreeSet::from(["pro".to_owned(), "spare".to_owned()]),
            applied: BTreeMap::new(),
            unsupported: BTreeSet::new(),
        },
        peer: &peer,
        online: true,
    };
    let portable = BTreeSet::new();
    let launch = Launch {
        task: "t",
        needs: &[],
        portable: &portable,
        pinned: None,
        now: 0,
    };
    let attempt = |journal: &mut Store, stations: &[Station<'_>]| {
        route(journal, &home, &launch, stations, &mut FirstChoice)
    };
    let both = [station("left"), station("right")];
    assert_eq!(attempt(&mut journal, &both).unwrap().machine, "left");
    let mut events = orbist_trace::subscribe();
    assert!(matches!(
        attempt(&mut journal, &[station("right")]),
        Err(Blocked::MachineGone)
    ));
    let mut trace = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| event["fields"]["task"] == "t");
    let pin = trace
        .find(|event| event["event"] == "machine.pinned")
        .unwrap();
    assert_eq!(pin["fields"]["machine"], "left");
    assert_eq!(pin["fields"]["model"], "large");
    assert!(trace.any(|event| event["event"] == "machine.blocked"
        && event["fields"]["reason"] == "machine unavailable"));
    refresh_models(&mut journal, Harness::Claude, &[]).unwrap();
    assert!(matches!(
        attempt(&mut journal, &both),
        Err(Blocked::ModelGone)
    ));
    refresh_models(&mut journal, Harness::Claude, std::slice::from_ref(&large)).unwrap();
    select_model(&mut journal, "pro", Harness::Claude, &large).unwrap();
    withdraw_account(&mut journal, "pro", Withdrawal::Removed).unwrap();
    assert!(matches!(
        attempt(&mut journal, &both),
        Err(Blocked::Withdrawn(Withdrawal::Removed))
    ));
    assert!(routed(&journal, "t").unwrap().is_none());
}

struct Lossy {
    peer: PeerIdentity,
    launched: u32,
    reachable: bool,
}

impl Adapter for Lossy {
    fn offer(&mut self, _: &str) -> Option<Offer> {
        None
    }

    fn launch(&mut self, _: &LaunchBinding) -> Option<Receipt> {
        self.launched += 1;
        None
    }

    fn find(&mut self, binding: &LaunchBinding) -> Found {
        match (self.reachable, self.launched) {
            (false, _) => Found::Unknown,
            (true, 0) => Found::Absent,
            (true, _) => Found::Launched(Receipt {
                binding: binding.clone(),
                peer: self.peer.clone(),
            }),
        }
    }
}

#[test]
fn reconcile_lost_receipt() {
    let folder = TempDir::new().unwrap();
    let home = Coordinator::new(
        PeerIdentity {
            node_key: NodeKey("node-home".into()),
            tailnet_id: TailnetId("team".into()),
            device_name: "home".into(),
        },
        ([100, 64, 0, 1], 4100).into(),
    );
    let mut journal = Store::open(&folder.path().join("journal.redb")).unwrap();
    let binding = LaunchBinding {
        task: "t".to_owned(),
        attempt: "1".to_owned(),
        machine: "worker".to_owned(),
        account: "pro".to_owned(),
        model: "large".to_owned(),
    };
    let changes = intend(&journal, &binding, 0).unwrap();
    journal.apply(&changes).unwrap();
    let mut adapter = Lossy {
        peer: home.identity().clone(),
        launched: 0,
        reachable: true,
    };

    let launch = |journal: &mut Store, adapter: &mut Lossy| start(journal, &home, adapter, "t");
    assert!(matches!(
        launch(&mut journal, &mut adapter),
        Err(BindError::Uncertain)
    ));
    adapter.reachable = false;
    assert!(matches!(
        launch(&mut journal, &mut adapter),
        Err(BindError::Uncertain)
    ));
    assert!(unreconciled(&journal, "t").unwrap());
    adapter.reachable = true;
    launch(&mut journal, &mut adapter).unwrap();
    assert!(!unreconciled(&journal, "t").unwrap());
    assert_eq!(adapter.launched, 1);
}
