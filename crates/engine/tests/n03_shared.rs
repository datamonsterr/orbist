#![cfg(unix)]
use std::fs;

use orbist_engine::execution::{Harness, share_state};

#[test]
fn link_only_allowlisted_state_between_login_roots() -> Result<(), Box<dyn std::error::Error>> {
    let roots = tempfile::tempdir()?;
    let (first, second) = (roots.path().join("a"), roots.path().join("b"));
    fs::create_dir_all(first.join("sessions"))?;
    fs::write(first.join("sessions/one.jsonl"), "public")?;
    fs::write(first.join("AGENTS.md"), "rules")?;
    fs::write(first.join("auth.json"), "TOKEN_CANARY")?;
    for _ in 0..2 {
        assert_eq!(
            share_state(Harness::Codex, &first, &second)?,
            ["sessions/", "AGENTS.md"]
        );
    }
    assert_eq!(
        fs::read_to_string(second.join("sessions/one.jsonl"))?,
        "public"
    );
    assert!(!second.join("auth.json").exists());
    Ok(())
}

#[test]
fn report_nothing_shared_when_the_target_keeps_its_own_copy()
-> Result<(), Box<dyn std::error::Error>> {
    let roots = tempfile::tempdir()?;
    let (first, second) = (roots.path().join("a"), roots.path().join("b"));
    fs::create_dir_all(first.join("projects"))?;
    fs::create_dir_all(second.join("projects"))?;
    assert_eq!(
        share_state(Harness::Claude, &first, &second)?,
        Vec::<&str>::new()
    );
    Ok(())
}
