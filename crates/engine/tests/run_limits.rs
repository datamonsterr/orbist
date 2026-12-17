#[allow(clippy::unwrap_used)]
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
    limits::tighten(
        j,
        "a",
        &Limits {
            silence: 900,
            no_progress: 500,
            ..Limits::default()
        },
    )?;
    let policy = limits::policy(j, "a")?;
    assert_eq!(policy.no_progress, 500);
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
        assert_eq!(run.state, RunState::Failed);
        assert_eq!(run.detail.contains("Review"), n == 4);
        assert!(run.detail.contains("Stalled"));
        assert_eq!(
            execution::attempts(&Journal(&mut home))?[0].consecutive_recoveries,
            n.min(3)
        );
    }
    Ok(())
}

#[test]
fn expired_reservation_frees_capacity() -> Result<(), Box<dyn std::error::Error>> {
    use orbist_fleet::Durable;
    let mut home = home(&scratch("limits-reclaim"));
    let j = &mut Journal(&mut home);
    let held = execution::Routed {
        machine: "local".into(),
        borrowed: vec![],
        account: None,
        model: None,
        reuse_session: false,
        kind: execution::WorkKind::Agent,
        resources: execution::Resources::default(),
        urgency: execution::Urgency::Normal,
        background: false,
        released: false,
    };
    j.record(&execution::claim_at("a", &held, 1)?)?;
    execution::reclaim_expired(j, 7200)?;
    assert_eq!(execution::reservations(j)?.len(), 1);
    execution::reclaim_expired(j, 7201)?;
    assert!(execution::reservations(j)?.is_empty());
    Ok(())
}

#[test]
fn warm_only_until_ttl() -> Result<(), Box<dyn std::error::Error>> {
    let mut home = home(&scratch("limits-routing"));
    let j = &mut Journal(&mut home);
    for name in ["first", "resume", "upstream"] {
        execution::add_route_option(
            j,
            execution::RouteOption {
                account: name.into(),
                local: name != "upstream",
                model: "m".into(),
            },
        )?;
    }
    let job = execution::RouteJob {
        mode: "Active".into(),
        level: "low".into(),
        stage: "build".into(),
        budget: None,
        estimate: 0,
    };
    execution::keep_route_job(j, "a", &job)?;
    limits::observe(j, "a", "resume", "Claude", 100, &Observation::Input(800))?;
    let warm = execution::decide_route_at(j, "a", 399)?.ok_or("no route")?;
    let cold = execution::decide_route_at(j, "a", 400)?.ok_or("no route")?;
    assert_eq!(warm.account, "resume");
    assert_eq!(cold.account, "first");
    assert!(
        cold.explanation(&job)
            .iter()
            .any(|s| s.contains("cold, estimated extra 800"))
    );
    Ok(())
}
