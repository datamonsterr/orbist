mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};
use std::time::Duration;

const SETTLE: Duration = Duration::from_secs(30);

#[tokio::test(start_paused = true)]
#[ignore = "pending N06-E20"]
async fn resume_after_process_exit() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    for task in ["build", "lint"] {
        sim.act("home", Action::Launch(task))?;
        sim.act("home", Action::SaveProgress(task, "one"))?;
    }
    sim.act("home", Action::SaveProgress("build", "two"))?;
    sim.kill("home");
    sim.advance(SETTLE).await;
    assert_eq!(
        sim.history("home", Record::ServiceStarts)?,
        ["initial", "crash"]
    );
    assert_eq!(
        sim.history("home", Record::ResumedFrom)?,
        ["build:two", "lint:one"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N06-E21"]
async fn reboot_across_publication() -> Result<(), Box<dyn std::error::Error>> {
    for (boundary, expected) in [
        ("before publish", "build:one"),
        ("after publish", "build:two"),
    ] {
        let mut sim = support::fleet(&[]).await?;
        sim.act("home", Action::Launch("build"))?;
        sim.act("home", Action::SaveProgress("build", "one"))?;
        sim.act("home", Action::InterruptSave("build", "two", boundary))?;
        sim.act("home", Action::Reboot)?;
        sim.advance(SETTLE).await;
        assert_eq!(
            sim.history("home", Record::ServiceStarts)?,
            ["initial", "boot"]
        );
        assert_eq!(sim.history("home", Record::ResumedFrom)?, [expected]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N06-E22"]
async fn deduplicate_recovery() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[]).await?;
    sim.act("home", Action::Launch("done"))?;
    sim.act("home", Action::Finish("done"))?;
    sim.act("home", Action::Launch("build"))?;
    sim.act("home", Action::SaveProgress("build", "one"))?;
    sim.act("home", Action::CrashAt("recovery before dispatch"))?;
    sim.act("home", Action::Reboot)?;
    sim.act("home", Action::OpenWindow)?;
    sim.act("home", Action::OpenWindow)?;
    sim.advance(SETTLE).await;
    assert_eq!(
        sim.history("home", Record::ServiceStarts)?,
        ["initial", "boot", "crash"]
    );
    assert_eq!(sim.history("home", Record::ResumedFrom)?, ["build:one"]);
    assert_eq!(sim.history("home", Record::ActiveAttempts)?, ["build"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N06-E23"]
async fn hold_effect_across_boot() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("service", Role::Worker)]).await?;
    sim.act("home", Action::CrashAt("after effect"))?;
    sim.act("home", Action::Invoke("t", "pay"))?;
    sim.partition("home", "service");
    for _ in 0..2 {
        sim.act("home", Action::Reboot)?;
        sim.advance(SETTLE).await;
        assert_eq!(sim.history("home", Record::Held)?, ["pay"]);
        assert_eq!(sim.history("service", Record::Effects)?, ["pay"]);
    }
    sim.heal("home", "service");
    sim.act("home", Action::Reconcile("pay"))?;
    assert_eq!(sim.history("home", Record::Held)?, [] as [String; 0]);
    assert_eq!(
        sim.history("home", Record::Journal("pay"))?,
        ["intent", "confirmed"]
    );
    assert_eq!(sim.history("service", Record::Effects)?, ["pay"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N06-E24"]
async fn continue_without_window() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[]).await?;
    sim.act("home", Action::OpenWindow)?;
    sim.act("home", Action::Launch("build"))?;
    sim.act("home", Action::CloseWindow)?;
    assert_eq!(sim.history("home", Record::ActiveAttempts)?, ["build"]);
    sim.act("home", Action::Finish("build"))?;
    sim.act("home", Action::OpenWindow)?;
    assert_eq!(sim.history("home", Record::Completed)?, ["build"]);
    assert_eq!(sim.history("home", Record::ServiceStarts)?, ["initial"]);
    assert_eq!(sim.history("home", Record::ResumedFrom)?, [] as [String; 0]);
    Ok(())
}
