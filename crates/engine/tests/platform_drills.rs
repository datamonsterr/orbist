#![allow(
    clippy::manual_assert_eq,
    reason = "Keep trace values out of assertion failures"
)]

use serde_json::{Value, json};
use std::{env, fs, path::PathBuf};

type Result = std::result::Result<(), Box<dyn std::error::Error>>;
const HOSTS: &[&str] = &["macos", "windows", "linux"];
const PHONES: &[&str] = &["ios", "android"];

fn drill(id: &str, platforms: &[&str], check: impl Fn(&Value)) -> Result {
    let Some(root) = env::var_os("ORBIST_PLATFORM_TRACES") else {
        return Ok(());
    };
    let directory = PathBuf::from(root).join(id);
    for platform in platforms {
        let bytes = fs::read(directory.join(format!("{platform}.json")))?;
        let trace: Value = serde_json::from_slice(&bytes)?;
        assert!(trace["platform"] == *platform && trace["case"] == id);
        check(&trace);
    }
    Ok(())
}

#[test]
fn compare_accounts() -> Result {
    drill("I03-E21", HOSTS, |trace| {
        for provider in [
            "codex",
            "claude",
            "antigravity",
            "subscription",
            "key",
            "custom",
        ] {
            for field in ["models", "use_on", "reset", "usage", "opt_out"] {
                let expected = &trace["infinitary"][provider][field];
                assert!(!expected.is_null() && *expected == trace["orbist"][provider][field]);
            }
        }
        for role in ["global", "project", "crew"] {
            for input in ["click", "enter"] {
                let switch = &trace[role][input];
                assert!(
                    switch["before"] == "a" && switch["selected"] == "b" && switch["actual"] == "b"
                );
            }
        }
        assert!(trace["report_canaries"] == json!([]));
    })
}

#[test]
fn reconnect_after_slow_answer() -> Result {
    drill("I07-E19", PHONES, |trace| {
        let progress = trace["received_bytes"]
            .as_array()
            .and_then(|values| values.iter().map(Value::as_u64).collect::<Option<Vec<_>>>());
        assert!(progress.is_some_and(
            |bytes| bytes.len() >= 2 && bytes.windows(2).all(|pair| pair[0] < pair[1])
        ));
        assert!(
            trace["progress_ms"].as_u64() > trace["timeout_ms"].as_u64()
                && trace["timeout_ms"].is_u64()
        );
        assert!(trace["progress_disconnects"] == 0 && trace["reply_ids"] == json!(["reply-a"]));
        assert!(
            trace["silent_state"] == "disconnected"
                && trace["last_byte_ms"].is_u64()
                && trace["last_contact_ms"] == trace["last_byte_ms"]
        );
        assert!(trace["paired_pin"] == "home-a" && trace["reconnected_pin"] == "home-a");
    })
}

#[test]
fn switch_paired_homes() -> Result {
    drill("I07-E20", PHONES, |trace| {
        assert!(trace["selected"] == json!(["a", "b"]) && trace["late_push"] == "a");
        assert!(
            trace["visible_after_push"] == json!(["b"])
                && trace["answer_destinations"] == json!(["b"])
        );
        assert!(trace["phone_launches"] == 0);
    })
}

#[test]
fn restart_owner_service() -> Result {
    drill("N06-E25", HOSTS, |trace| {
        for phase in ["kill", "reboot"] {
            let service = &trace[phase];
            assert!(service["window_open"] == false && service["manual_starts"] == 0);
            assert!(
                service["profiles"] == json!(["owner"]) && service["resumed"] == json!(["safe"])
            );
            assert!(
                service["held"] == json!(["uncertain"])
                    && service["elevated"] == false
                    && service["peak_writers"] == 1
            );
        }
    })
}

#[test]
fn launch_without_so() -> Result {
    drill("R01-E17", HOSTS, |trace| {
        assert!(trace["so_components"] == json!([]));
        for client in ["desktop", "headless"] {
            for driver in ["codex", "claude", "antigravity"] {
                let run = &trace[client][driver];
                let approved = &run["approved"];
                assert!(approved["harness"] == driver);
                for field in ["machine", "account", "endpoint", "model"] {
                    assert!(approved[field].as_str().is_some_and(|s| !s.is_empty()));
                }
                assert!(*approved == run["launched"]);
                assert!(run["so_processes"] == 0 && run["so_connections"] == 0);
                assert!(run["missing_result"] == "refused" && run["fallback_launches"] == 0);
            }
        }
    })
}

#[test]
fn compare_cli_switches() -> Result {
    drill("R01-E18", HOSTS, |trace| {
        assert!(trace["homes"] == json!(["a", "b"]) && trace["foreign_auth_canaries"] == json!([]));
        assert!(
            trace["shared"] == json!(["AGENTS.md", "archived_sessions", "safe_caches", "sessions"])
        );
        for mode in ["concurrent_prompt", "cancel_continue"] {
            let reference = &trace["orca"][mode];
            assert!(reference.as_array().is_some_and(|events| events.len() >= 2));
            assert!(*reference == trace["agy_acp"][mode]);
        }
    })
}
