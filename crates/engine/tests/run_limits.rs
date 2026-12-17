mod support;
use orbist_engine::{
    desktop::{self, Journal, RunState, Setup},
    execution::{
        self, DriveError, Programs,
        limits::{self, Limits, Observation},
    },
};
use support::{home, scratch};

#[test]
fn cache_age_and_usage() -> Result<(), Box<dyn std::error::Error>> {
    let mut home = home(&scratch("limits-cache"));
    let j = &mut Journal(&mut home);
    let limits = Limits {
        context: Some(200_000),
        ..Limits::default()
    };
    limits::configure(j, Some("a"), &limits)?;
    let policy = limits::policy(j, "a")?.tightened(&Limits {
        silence: 900,
        ..Limits::default()
    });
    assert_eq!(policy.context, Some(200_000));
    assert_eq!(policy.silence, 600);
    limits::observe(j, "a", "first", "Claude", 100, &Observation::Input(200_000))?;
    let Some(cache) = limits::cache(j, "a")? else {
        return Err("missing cache".into());
    };
    assert!(cache.warm(&policy, 399));
    assert!(!cache.warm(&policy, 400));
    limits::observe(
        j,
        "a",
        "first",
        "Claude",
        400,
        &Observation::Cold(cache.input),
    )?;
    limits::observe(j, "a", "first", "Claude", 401, &Observation::Compaction)?;
    let usage = execution::usage_report(j)?;
    assert!(
        usage
            .iter()
            .any(|line| line.contains("cold 1, large 1, compactions 1"))
    );
    Ok(())
}

#[test]
fn stall_recovery_budget() -> Result<(), Box<dyn std::error::Error>> {
    let data = scratch("limits-budget");
    let mut home = home(&data);
    let programs = Programs::none();
    let setup = Setup {
        data: &data,
        programs: &programs,
    };
    desktop::queue_run(&mut home, "a")?;
    execution::start_attempt(&mut Journal(&mut home), "a")?;
    for n in 1..=4 {
        desktop::settle_run(
            &mut home,
            setup,
            "a",
            Err(DriveError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Stalled: no progress",
            ))),
        )?;
        let run = &desktop::runs(&home)?[0];
        assert_eq!(
            run.state,
            if n == 4 {
                RunState::WaitingOnUser
            } else {
                RunState::Failed
            }
        );
        assert!(run.detail.contains("Stalled"));
        assert_eq!(
            execution::attempts(&Journal(&mut home))?[0].consecutive_recoveries,
            n.min(3)
        );
    }
    Ok(())
}
