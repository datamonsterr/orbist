use super::*;
use crate::execution::{Cause, CutOff};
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
            observed_at: None,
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
                observed_at: None,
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
        assert_eq!(held_assignments(&store)?, Vec::<String>::new());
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
            observed_at: None,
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
    assert_eq!(interrupted(&store)?, []);
    dispatch_recovery(&mut store, "task")?;
    assert_eq!(resumed(&store)?, Vec::<String>::new());
    resume_pools(&mut store, 60)?;
    assert_eq!(resumed(&store)?, ["task"]);
    Ok(())
}

#[test]
fn native_cutoff_preserves_cause_and_only_arms_a_known_future_reset() -> Result {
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

fn report(store: &mut Store, task: &str, now: u64, cause: Cause, resets_at: Option<u64>) -> Result {
    let signal = CutOff {
        cause,
        pool: "pool".into(),
        resets_at,
    };
    record_cut_off(store, task, now, Some(&signal), |_| Ok(None))?;
    Ok(())
}

#[test]
fn outage_just_under_a_day_resumes_once_and_a_repeat_cutoff_cannot_loop() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pool.redb");
    hold(&mut Store::open(&path)?)?;
    let mut store = Store::open(&path)?;
    let now = 60 + 86_399;
    resume_pools(&mut store, now)?;
    resume_pools(&mut store, now)?;
    assert_eq!(
        assignment(&store, "task")?.ok_or("missing")?.turns,
        ["a:checkpoint"]
    );

    report(&mut store, "task", now, Cause::RateLimit, Some(now))?;
    drop(store);
    let mut store = Store::open(&path)?;
    for at in [now - 1, now, now + 1, now + 86_400] {
        resume_pools(&mut store, at)?;
    }
    let held = assignment(&store, "task")?.ok_or("missing")?;
    assert!(held.held && held.resume.is_none());
    assert_eq!(held.turns, ["a:checkpoint"]);
    Ok(())
}

#[test]
fn auth_without_a_future_reset_stays_exhausted_despite_an_old_window() -> Result {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("pool.redb"))?;
    record_window(
        &mut store,
        "a",
        "pool",
        Window {
            observed_at: None,
            name: "daily".into(),
            remaining: 50,
            resets_at: 60,
        },
        0,
    )?;
    bind_pool(&mut store, "task", "a", "pool", "Pinned:a")?;
    report(&mut store, "task", 61, Cause::Auth, None)?;
    resume_pools(&mut store, 61 + 86_400)?;
    let held = assignment(&store, "task")?.ok_or("missing")?;
    assert!(held.held && held.resume.is_none() && held.turns.is_empty());
    assert!(!available(&store, "a", "pool", 61 + 86_400)?);
    Ok(())
}

#[test]
fn far_future_reset_survives_clock_rollback_without_overflow() -> Result {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("pool.redb"))?;
    bind_pool(&mut store, "task", "a", "pool", "Pinned:a")?;
    report(&mut store, "task", 100, Cause::Quota, Some(u64::MAX - 1))?;
    next_turn(&mut store, "task", "saved")?;
    for at in [1, 100, u64::MAX - 2] {
        resume_pools(&mut store, at)?;
        assert_eq!(held_assignments(&store)?, ["task"]);
    }
    resume_pools(&mut store, u64::MAX - 1)?;
    resume_pools(&mut store, u64::MAX)?;
    assert_eq!(
        assignment(&store, "task")?.ok_or("missing")?.turns,
        ["a:saved"]
    );
    Ok(())
}

fn hold_pair(store: &mut Store, resets: [u64; 2]) -> Result {
    for task in ["z", "a"] {
        bind_pool(store, task, "owner", "pool", "Pinned:owner")?;
    }
    for (task, reset) in ["z", "a"].into_iter().zip(resets) {
        report(store, task, 10, Cause::RateLimit, Some(reset))?;
        next_turn(store, task, task)?;
    }
    Ok(())
}

#[test]
fn overlapping_cutoffs_wait_for_the_later_reset_in_either_order() -> Result {
    for resets in [[60, 90], [90, 60]] {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(&dir.path().join("pool.redb"))?;
        hold_pair(&mut store, resets)?;
        resume_pools(&mut store, 60)?;
        assert!(!available(&store, "owner", "pool", 60)?);
        assert_eq!(held_assignments(&store)?, ["a", "z"]);
        resume_pools(&mut store, 90)?;
        resume_pools(&mut store, 91)?;
        for task in ["a", "z"] {
            assert_eq!(
                assignment(&store, task)?.ok_or("missing")?.turns,
                [format!("owner:{task}")]
            );
        }
    }
    Ok(())
}

#[test]
fn interrupted_heartbeat_resumes_in_task_order_without_repeating_the_first() -> Result {
    use orbist_store::{Record, Scope};

    struct FailSecond(Store, usize);

    impl Durable for FailSecond {
        fn records(&self, scope: Scope) -> std::result::Result<Vec<Record>, ReplicaError> {
            Durable::records(&self.0, scope)
        }

        fn record(&mut self, changes: &[Change]) -> std::result::Result<(), ReplicaError> {
            self.1 += 1;
            if self.1 == 2 {
                return Err(ReplicaError::Unreplicated);
            }
            self.0.record(changes)
        }
    }

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pool.redb");
    let mut store = Store::open(&path)?;
    hold_pair(&mut store, [60, 60])?;
    let mut interrupted = FailSecond(store, 0);
    assert!(matches!(
        resume_pools(&mut interrupted, 60),
        Err(ReplicaError::Unreplicated)
    ));
    assert_eq!(held_assignments(&interrupted)?, ["z"]);
    assert_eq!(
        assignment(&interrupted, "a")?.ok_or("missing")?.turns,
        ["owner:a"]
    );
    drop(interrupted);

    let mut store = Store::open(&path)?;
    resume_pools(&mut store, 61)?;
    resume_pools(&mut store, 62)?;
    for task in ["a", "z"] {
        assert_eq!(
            assignment(&store, task)?.ok_or("missing")?.turns,
            [format!("owner:{task}")]
        );
    }
    Ok(())
}

#[test]
fn metered_admission_and_cooldown() -> Result {
    let legacy: Window = serde_json::from_str(r#"{"name":"daily","remaining":1,"resets_at":60}"#)?;
    assert_eq!(legacy.observed_at, None);
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("quota.redb"))?;
    assert!(available(&store, "a", "pool", 1)?);
    set_account_metric(&mut store, "a", "metered", "true")?;
    assert!(!available(&store, "a", "pool", 1)?);
    let mut reading = crate::execution::Reading {
        window: 1,
        remaining: 1,
        limit: None,
        resets_at: None,
        window_ms: None,
        percentage: false,
    };
    crate::execution::apply_reading(&mut store, "a", Ok(Some(reading)), 1000)?;
    assert!(available(&store, "a", "pool", 2)?);
    assert!(!available(&store, "a", "pool", 122)?);
    crate::execution::apply_reading(&mut store, "a", Err("offline"), 123_000)?;
    assert!(!available(&store, "a", "pool", 123)?);
    reading.remaining = 0;
    crate::execution::apply_reading(&mut store, "a", Ok(Some(reading)), 124_000)?;
    assert!(!available(&store, "a", "pool", 124)?);
    fast_failure(&mut store, "b", "auth", 1)?;
    assert!(available(&store, "b", "pool", 2)?);
    fast_failure(&mut store, "b", "auth", 3)?;
    assert!(!available(&store, "b", "pool", 4)?);
    assert!(available(&store, "c", "pool", 4)?);
    assert!(available(&store, "b", "pool", 123)?);
    Ok(())
}

#[test]
fn spread_sequential_launches_after_release() -> Result {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("spread.redb"))?;
    for id in ["c", "b", "a"] {
        crate::execution::record_login(&mut store, id, "claude")?;
    }
    for i in 0..30 {
        let launch = crate::execution::launch_agent(&mut store, dir.path(), "task", "Auto")?;
        assert_eq!(launch.account, ["a", "b", "c"][i % 3]);
        crate::execution::finish_agent(&mut store, dir.path(), "task")?;
    }
    Ok(())
}
