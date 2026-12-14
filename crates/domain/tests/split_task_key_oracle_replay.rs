use orbist_domain::split_task_key;
use serde_json::{Value, json};

const INPUTS: &str = include_str!("../../../parity/split-task-key/inputs.jsonl");
const CASES: &str = include_str!("../../../parity/split-task-key/cases.jsonl");

#[test]
fn split_task_key_oracle_replay() {
    let mut discrepancies = Vec::new();
    let input_count = INPUTS.lines().count();
    let case_count = CASES.lines().count();
    if input_count == 0 || input_count != case_count {
        discrepancies.push(format!(
            "{input_count} input rows, {case_count} recorded rows"
        ));
    }

    for (index, (input, case)) in INPUTS.lines().zip(CASES.lines()).enumerate() {
        let row = index + 1;
        let (Ok(input), Ok(case)) = (
            serde_json::from_str::<Value>(input),
            serde_json::from_str::<Value>(case),
        ) else {
            discrepancies.push(format!("row {row}: invalid JSON"));
            continue;
        };
        let (Some("splitTaskKey"), Some([Value::String(key)])) = (
            input["fn"].as_str(),
            input["args"].as_array().map(Vec::as_slice),
        ) else {
            discrepancies.push(format!("row {row}: invalid input {input}"));
            continue;
        };
        if case["fn"] != input["fn"] || case["args"] != input["args"] {
            discrepancies.push(format!(
                "row {row}: input {input} differs from recording {case}"
            ));
            continue;
        }
        let actual = split_task_key(key)
            .map(|parts| json!({ "project": parts.project, "number": parts.number }));
        let actual = json!(actual);
        if case.get("ok") != Some(&actual) {
            discrepancies.push(format!(
                "row {row} ({key:?}): Rust returned {actual}, recorded {case}"
            ));
        }
    }
    assert!(discrepancies.is_empty(), "\n{}", discrepancies.join("\n"));
}
