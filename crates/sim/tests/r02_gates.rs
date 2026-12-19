#[path = "support/disk.rs"]
mod disk;
mod support;
use orbist_fleet::{Liveness, SessionError};
use orbist_protocol::{AttemptState, Refusal, Role};
use orbist_sim::journey::{Backend, Record};
use orbist_sim::{Sim, SimError, attempt};

#[tokio::test(start_paused = true)]
async fn isolate_recovery_journey() -> Result<(), Box<dyn std::error::Error>> {
    let first = disk::Disk::new("r02-first")?;
    let second = disk::Disk::new("r02-second")?;
    let mut results = Vec::new();
    for disk in [first, second] {
        let mut sim = Sim::new("home", "isolated");
        let work = attempt("seed-7", "1");
        sim.reopen_home(&disk.store())?;
        assert_eq!(sim.state(&work), None);
        sim.add("worker", Role::Worker, "isolated")?;
        sim.pair("worker").await?;
        sim.assign("worker", &work)?;
        sim.sync("worker").await?;
        sim.partition("home", "worker");
        sim.complete("worker", &work, "done")?;
        sim.kill("home");
        sim.reopen_home(&disk.store())?;
        sim.restart("home");
        sim.heal("home", "worker");
        sim.sync("worker").await?;
        sim.assign("worker", &work)?;
        sim.sync("worker").await?;
        assert_eq!(sim.executions("worker"), 1);
        results.push(sim.state(&work));
    }
    assert_eq!(
        results,
        [
            Some(AttemptState::Completed {
                output: "done".into()
            }),
            Some(AttemptState::Completed {
                output: "done".into()
            })
        ]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn separate_real_network_runs() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    sim.sync("worker").await?;
    assert_eq!(sim.liveness("worker"), Some(Liveness::Online));
    sim.partition("home", "worker");
    assert!(sim.sync("worker").await.is_err());
    sim.heal("home", "worker");
    sim.sync("worker").await?;
    if std::env::var("ORBIST_TAILNET").as_deref() == Ok("1") {
        let mut live = Sim::live(Backend::System)?;
        live.pair("worker").await?;
        assert_eq!(live.liveness("worker"), Some(Liveness::Online));
    } else {
        assert!(matches!(
            Sim::live(Backend::System),
            Err(orbist_sim::journey::Unsupported("tailnet disabled"))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn isolate_test_credentials() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("ORBIST_TAILNET").as_deref() != Ok("1") {
        return Ok(());
    }
    let mut sim = Sim::live(Backend::System)?;
    for name in ["wrong-pin", "foreign"] {
        assert!(sim.pair(name).await.is_err());
        assert_eq!(sim.liveness(name), None);
    }
    sim.pair("worker").await?;
    sim.remove("worker")?;
    assert!(matches!(
        sim.sync("worker").await,
        Err(SimError::Session(SessionError::Refused {
            reason: Refusal::Revoked,
            ..
        }))
    ));
    assert_eq!(
        sim.history("home", Record::Disclosures)?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("home", Record::Fallbacks)?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn concurrent_identical_fleets_are_isolated() -> Result<(), Box<dyn std::error::Error>> {
    let (mut left, mut right) = tokio::try_join!(
        support::fleet(&[("worker", Role::Worker)]),
        support::fleet(&[("worker", Role::Worker)])
    )?;
    let work = attempt("seed", "1");
    left.assign("worker", &work)?;
    right.assign("worker", &work)?;
    left.partition("home", "worker");
    let (blocked, delivered) = tokio::join!(left.sync("worker"), right.sync("worker"));
    assert!(blocked.is_err());
    delivered?;
    assert_eq!(
        (left.executions("worker"), right.executions("worker")),
        (0, 1)
    );
    right.remove("worker")?;
    left.heal("home", "worker");
    left.sync("worker").await?;
    assert_eq!(left.executions("worker"), 1);
    assert!(matches!(
        right.sync("worker").await,
        Err(SimError::Session(SessionError::Refused {
            reason: Refusal::Revoked,
            ..
        }))
    ));
    Ok(())
}
