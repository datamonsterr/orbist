#![allow(clippy::unwrap_used, clippy::panic)]

use orbist_domain::split_task_key;
use orbist_engine::execution::{Candidate, Journey, RecordingError, compare, recorded};
use serde_json::{Value, json};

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
