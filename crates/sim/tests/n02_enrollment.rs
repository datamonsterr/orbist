#[path = "support/disk.rs"]
mod disk;
mod support;
use orbist_fleet::{Liveness, SessionError};
use orbist_protocol::{AttemptState, Progress, Refusal, Role};
use orbist_sim::journey::{Action, Backend, Record};
use orbist_sim::{Sim, SimError, attempt};

#[tokio::test]
async fn join_two_networks() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("ORBIST_TAILNET").as_deref() != Ok("1") {
        return Ok(());
    }
    let mut sim = Sim::live(Backend::System)?;
    sim.act("home", Action::Start("existing", "home"))?;
    sim.act("home", Action::HeadlessJoin("remote", "Worker"))?;
    sim.pair("second").await?;
    sim.act("home", Action::Batch("a,b,c"))?;
    assert_eq!(sim.history("home", Record::Nearby)?, ["remote", "second"]);
    assert_eq!(sim.history("remote", Record::Running)?, ["a"]);
    assert_eq!(sim.history("second", Record::Running)?, ["b"]);
    assert_eq!(sim.history("home", Record::Queue)?, ["c"]);
    assert_eq!(
        sim.history("home", Record::Completed)?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("home", Record::Owner("existing"))?, ["home"]);
    Ok(())
}

#[tokio::test]
async fn exercise_builtin_join() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("ORBIST_TAILNET").as_deref() != Ok("1") {
        return Ok(());
    }
    let mut sim = Sim::live(Backend::BuiltIn)?;
    let offer = sim.offer("worker", Role::Worker)?;
    sim.enroll("worker", &offer).await?;
    sim.sync("worker").await?;
    assert!(matches!(
        sim.enroll("worker", &offer).await,
        Err(SimError::Session(SessionError::Refused {
            reason: Refusal::CredentialReused,
            ..
        }))
    ));
    sim.act("worker", Action::IdentityFault("wrong pin"))?;
    assert!(sim.sync("worker").await.is_err());
    assert_eq!(
        sim.history("worker", Record::Disclosures)?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test]
async fn deny_shared_tailnet_node() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("ORBIST_TAILNET").as_deref() != Ok("1") {
        return Ok(());
    }
    let mut sim = Sim::live(Backend::System)?;
    assert!(matches!(
        sim.pair("foreign").await,
        Err(SimError::Session(SessionError::Refused {
            reason: Refusal::ForeignTailnet,
            ..
        }))
    ));
    assert_eq!(sim.liveness("foreign"), None);
    assert!(sim.assign("foreign", &attempt("t", "a")).is_err());
    assert_eq!(sim.executions("foreign"), 0);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn bound_batch_capacity() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Slots("left", "1"))?;
    sim.act("home", Action::Slots("right", "2"))?;
    sim.act("home", Action::Batch("a,b,c,d"))?;
    assert_eq!(sim.history("left", Record::Running)?, ["a"]);
    assert_eq!(sim.history("right", Record::Running)?, ["b", "c"]);
    assert_eq!(sim.history("home", Record::Queue)?, ["d"]);
    assert_eq!(
        sim.history("home", Record::Attempts)?,
        ["a:1", "b:1", "c:1", "d:1"]
    );
    sim.sync("left").await?;
    sim.sync("right").await?;
    assert_eq!(sim.executions("left"), 1);
    assert_eq!(sim.executions("right"), 2);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reconcile_lost_assignment() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    let work = attempt("t", "a");
    sim.assign("left", &work)?;
    sim.partition("home", "left");
    let other = attempt("independent", "b");
    sim.assign("right", &other)?;
    sim.sync("right").await?;
    assert_eq!(sim.state(&work), Some(AttemptState::Pending));
    assert_eq!(sim.state(&other), Some(AttemptState::Running));
    sim.heal("home", "left");
    sim.act("home", Action::ReleaseUnstarted("t", "left"))?;
    sim.assign("right", &work)?;
    sim.sync("right").await?;
    sim.sync("left").await?;
    assert_eq!(sim.state(&work), Some(AttemptState::Running));
    assert_eq!(sim.executions("left"), 0);
    assert_eq!(sim.executions("right"), 2);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn hold_running_attempt() -> Result<(), Box<dyn std::error::Error>> {
    for boundary in ["safe checkpoint", "uncertain effect"] {
        let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
        sim.act("home", Action::Fault("lose start receipt"))?;
        sim.act("home", Action::Start("t", "left"))?;
        sim.act("left", Action::Fault(boundary))?;
        sim.partition("home", "left");
        sim.act("home", Action::RetryOn("t", "right"))?;
        assert_eq!(sim.executions("right"), 0);
        sim.heal("home", "left");
        sim.sync("left").await?;
        sim.act("home", Action::RetryOn("t", "right"))?;
        if boundary == "safe checkpoint" {
            assert_eq!(sim.history("home", Record::Owner("t"))?, ["right"]);
            assert_eq!(sim.history("right", Record::Resumes("t"))?, ["checkpoint"]);
        } else {
            assert_eq!(sim.history("home", Record::Held)?, ["t"]);
            assert_eq!(sim.history("home", Record::Effects)?, Vec::<String>::new());
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reconcile_output_replay() -> Result<(), Box<dyn std::error::Error>> {
    let disk = disk::Disk::new("n02-output")?;
    let mut sim = Sim::new("home", "team");
    sim.reopen_home(&disk.store())?;
    for (peer, role) in [("worker", Role::Worker), ("view", Role::Phone)] {
        sim.add(peer, role, "team")?;
        sim.pair(peer).await?;
    }
    let a = attempt("t", "1");
    let b = attempt("other", "1");
    sim.assign("worker", &a)?;
    sim.assign("worker", &b)?;
    sim.sync("worker").await?;
    sim.sleep_laptop("view");
    sim.partition("home", "worker");
    sim.complete("worker", &b, "second")?;
    sim.complete("worker", &a, "first")?;
    sim.kill("worker");
    sim.restart("worker");
    sim.heal("home", "worker");
    sim.sync("worker").await?;
    sim.kill("home");
    sim.reopen_home(&disk.store())?;
    sim.restart("home");
    assert_eq!(
        sim.state(&a),
        Some(AttemptState::Completed {
            output: "first".into()
        })
    );
    sim.assign("worker", &a)?;
    sim.sync("worker").await?;
    let progress = Progress {
        stage: "completed".into(),
        text: "first".into(),
        steps: None,
    };
    sim.record_progress(&a, progress.clone())?;
    sim.wake("view");
    sim.watch("view", &a)?;
    sim.sync("view").await?;
    assert_eq!(sim.progress("view"), Some(progress));
    assert_eq!(sim.liveness("view"), Some(Liveness::Online));
    for (work, output) in [(a, "first"), (b, "second")] {
        assert_eq!(
            sim.state(&work),
            Some(AttemptState::Completed {
                output: output.into()
            })
        );
    }
    assert_eq!(sim.executions("worker"), 2);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn refuse_manual_placement() -> Result<(), Box<dyn std::error::Error>> {
    for reason in ["paused", "revoked", "incompatible"] {
        let mut sim = support::fleet(&[
            ("view", Role::Phone),
            ("left", Role::Worker),
            ("right", Role::Worker),
        ])
        .await?;
        sim.act("view", Action::Place("a", "left"))?;
        assert_eq!(sim.history("home", Record::Owner("a"))?, ["left"]);
        sim.act("home", Action::Restrict("left", reason))?;
        sim.act("view", Action::Place("b", "left"))?;
        assert_eq!(sim.history("view", Record::Refusals)?, [reason]);
        assert_eq!(
            sim.history("home", Record::Owner("b"))?,
            Vec::<String>::new()
        );
        assert_eq!(sim.history("right", Record::Running)?, Vec::<String>::new());
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reject_revoked_reconnect() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    let pending = attempt("queued", "1");
    sim.partition("home", "worker");
    sim.assign("worker", &pending)?;
    sim.remove("worker")?;
    sim.heal("home", "worker");
    assert!(matches!(
        sim.sync("worker").await,
        Err(SimError::Session(SessionError::Refused {
            reason: Refusal::Revoked,
            ..
        }))
    ));
    assert!(matches!(
        sim.assign("worker", &attempt("new", "1")),
        Err(SimError::Refused(Refusal::Revoked))
    ));
    assert_eq!(sim.liveness("worker"), Some(Liveness::Revoked));
    assert_eq!(sim.state(&pending), Some(AttemptState::Pending));
    assert_eq!(sim.executions("worker"), 0);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn isolate_late_attempt_output() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    let first = attempt("build", "1");
    let second = attempt("build", "2");
    sim.assign("left", &first)?;
    sim.sync("left").await?;
    sim.partition("home", "left");
    sim.complete("left", &first, "old")?;
    sim.assign("right", &second)?;
    sim.sync("right").await?;
    sim.complete("right", &second, "new")?;
    sim.sync("right").await?;
    assert_eq!(sim.state(&first), Some(AttemptState::Running));
    sim.heal("home", "left");
    sim.sync("left").await?;
    sim.sync("right").await?;
    for (key, output) in [(first, "old"), (second, "new")] {
        assert_eq!(
            sim.state(&key),
            Some(AttemptState::Completed {
                output: output.into()
            })
        );
    }
    assert_eq!(sim.executions("left"), 1);
    assert_eq!(sim.executions("right"), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn recheck_checkpoint_destination() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Start("t", "left"))?;
    sim.act("left", Action::Fault("safe checkpoint"))?;
    sim.partition("home", "left");
    sim.act("home", Action::Restrict("right", "paused"))?;
    sim.heal("home", "left");
    sim.sync("left").await?;
    sim.act("home", Action::RetryOn("t", "right"))?;
    sim.sync("right").await?;
    assert_eq!(sim.state(&attempt("t", "1")), Some(AttemptState::Running));
    assert_eq!(sim.state(&attempt("t", "2")), None);
    assert_eq!(sim.executions("right"), 0);
    assert_eq!(sim.history("home", Record::Owner("t"))?, ["left"]);
    assert_eq!(sim.history("home", Record::Refusals)?, ["paused"]);
    assert_eq!(
        sim.history("right", Record::Resumes("t"))?,
        Vec::<String>::new()
    );
    sim.act("home", Action::Configure("right", "Dedicated"))?;
    sim.act("home", Action::RetryOn("t", "right"))?;
    sim.sync("right").await?;
    assert_eq!(sim.state(&attempt("t", "2")), Some(AttemptState::Running));
    assert_eq!(sim.executions("right"), 1);
    assert_eq!(sim.history("right", Record::Resumes("t"))?, ["checkpoint"]);
    Ok(())
}
