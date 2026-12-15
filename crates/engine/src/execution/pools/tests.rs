use super::*;
use orbist_store::Store;

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

#[test]
fn require_future_reset_and_strict_hold() {
    let mut held = Assignment {
        account: Some("a".into()),
        mode: "Pinned:a".into(),
        cut_off: true,
        held: true,
        ..Assignment::default()
    };
    for reset in [None, Some(9), Some(10)] {
        assert_eq!(recovery(&held, reset, 10, 10), None);
    }
    assert_eq!(recovery(&held, Some(11), 10, 10), Some(Decision::Arm(11)));
    assert_eq!(recovery(&held, Some(11), 10, 11), Some(Decision::Fire));
    for mode in ["Pinned:b", "Auto", "Pinned:a:failover"] {
        held.mode = mode.into();
        assert_eq!(recovery(&held, Some(11), 10, 10), None);
    }
}

fn hold(store: &mut Store) -> Result {
    record_window(
        store,
        "a",
        "pool",
        Window {
            name: "daily".into(),
            remaining: 80,
            resets_at: 60,
        },
        0,
    )?;
    select_account(store, "task", "pool", "Pinned:a")?;
    cut_off(store, "task", 10)?;
    next_turn(store, "task", "checkpoint")?;
    Ok(())
}

#[test]
fn late_sample_cannot_release_before_reset_and_restart_cannot_repeat_it() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pool.redb");
    {
        let mut store = Store::open(&path)?;
        hold(&mut store)?;
        record_window(
            &mut store,
            "a",
            "pool",
            Window {
                name: "daily".into(),
                remaining: 90,
                resets_at: 120,
            },
            59,
        )?;
        resume_pools(&mut store, 59)?;
        assert_eq!(held_assignments(&store)?, ["task"]);
        assert_eq!(pool_account(&store, "a")?.pools["pool"][0].remaining, 0);
    }
    {
        let mut store = Store::open(&path)?;
        resume_pools(&mut store, 60)?;
        assert!(held_assignments(&store)?.is_empty());
        assert_eq!(
            assignment(&store, "task")?.ok_or("missing")?.turns,
            ["a:checkpoint"]
        );
    }
    let mut store = Store::open(&path)?;
    resume_pools(&mut store, 61)?;
    assert_eq!(
        assignment(&store, "task")?.ok_or("missing")?.turns,
        ["a:checkpoint"]
    );
    Ok(())
}

#[test]
fn expire_after_a_day_overdue() -> Result {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("pool.redb"))?;
    hold(&mut store)?;
    resume_pools(&mut store, 60 + 86_400)?;
    let held = assignment(&store, "task")?.ok_or("missing")?;
    assert!(held.held && held.resume.is_none() && held.turns.is_empty());
    Ok(())
}

#[test]
fn respect_stop_and_account_barriers_at_reset() -> Result {
    for stop in [true, false] {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(&dir.path().join("pool.redb"))?;
        hold(&mut store)?;
        if stop {
            crate::execution::request_stop(&mut store, "task")?;
        } else {
            set_account_metric(&mut store, "a", "enabled", "false")?;
        }
        resume_pools(&mut store, 60)?;
        let held = assignment(&store, "task")?.ok_or("missing")?;
        assert!(held.held && held.resume.is_none() && held.turns.is_empty());
    }
    Ok(())
}

#[test]
fn switching_accounts_cancels_the_old_arm() -> Result {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("pool.redb"))?;
    hold(&mut store)?;
    record_window(
        &mut store,
        "b",
        "pool",
        Window {
            name: "daily".into(),
            remaining: 50,
            resets_at: 90,
        },
        20,
    )?;
    select_account(&mut store, "task", "pool", "Pinned:b")?;
    resume_pools(&mut store, 60)?;
    let held = assignment(&store, "task")?.ok_or("missing")?;
    assert_eq!(held.account.as_deref(), Some("b"));
    assert!(!held.held && held.resume.is_none() && held.turns.is_empty());
    Ok(())
}

#[test]
fn restart_dispatch_rechecks_a_new_pool_hold() -> Result {
    use crate::execution::{dispatch_recovery, interrupted, record_start, resumed, start_attempt};

    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("pool.redb"))?;
    start_attempt(&mut store, "task")?;
    record_start(&mut store, "crash")?;
    assert_eq!(interrupted(&store)?.len(), 1);
    hold(&mut store)?;
    assert!(interrupted(&store)?.is_empty());
    dispatch_recovery(&mut store, "task")?;
    assert!(resumed(&store)?.is_empty());
    resume_pools(&mut store, 60)?;
    assert_eq!(resumed(&store)?, ["task"]);
    Ok(())
}

#[test]
fn native_cutoff_preserves_cause_and_only_arms_a_known_future_reset() -> Result {
    use crate::execution::{Cause, CutOff};
    for (cause, reset) in [
        (Cause::Quota, Some(60)),
        (Cause::RateLimit, Some(10)),
        (Cause::Auth, None),
    ] {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(&dir.path().join("pool.redb"))?;
        bind_pool(&mut store, "task", "a", "gemini", "Pinned:a")?;
        register_pool(&mut store, "b", "gemini")?;
        let signal = CutOff {
            cause,
            pool: "gemini".into(),
            resets_at: reset,
        };
        record_cut_off(&mut store, "task", 10, Some(&signal), |_| Ok(None))?;
        let held = assignment(&store, "task")?.ok_or("missing hold")?;
        assert_eq!(held.failure, Some(signal));
        assert_eq!(held.offers, ["Switch to b"]);
        assert_eq!(held.resume.is_some(), reset == Some(60));
        assert!(available(&store, "a", "claude", 11)?);
        resume_pools(&mut store, 60)?;
        assert_eq!(held_assignments(&store)?.is_empty(), reset == Some(60));
        if reset.is_none() {
            assert!(!available(&store, "a", "gemini", 60)?);
        }
    }
    Ok(())
}
