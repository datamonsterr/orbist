mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
#[ignore = "pending R01-E03"]
async fn bind_adapter_selection() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("view", Role::Phone),
        ("left", Role::Worker),
        ("right", Role::Worker),
    ])
    .await?;
    sim.act("home", Action::Configure("adapter", "SO"))?;
    sim.act("home", Action::Pin("t", "right", "pro", "large"))?;
    sim.act("view", Action::Approve("t", "once"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(
        sim.history("right", Record::Selection("t"))?,
        ["right", "pro", "large"]
    );
    assert_eq!(sim.history("left", Record::Running)?, Vec::<String>::new());
    assert_eq!(sim.history("home", Record::Attempts)?, ["t:1"]);
    assert_eq!(sim.history("home", Record::Consumed)?, ["t"]);
    assert_eq!(sim.history("home", Record::Owner("t"))?, ["right"]);
    assert_eq!(
        sim.history("home", Record::Journal("t"))?,
        ["assigned", "started"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending R01-E05"]
async fn reject_rerouting_race() -> Result<(), Box<dyn std::error::Error>> {
    for change in ["revoked", "capacity exhausted"] {
        let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
        sim.act("home", Action::Configure("adapter", "SO"))?;
        sim.act("home", Action::Pin("t", "left", "pro", "large"))?;
        sim.act("home", Action::Approve("t", "once"))?;
        sim.act("home", Action::Discover("left"))?;
        sim.act("home", Action::Restrict("left", change))?;
        sim.act("home", Action::Launch("t"))?;
        assert_eq!(sim.history("home", Record::Refusals)?, [change]);
        assert_eq!(sim.history("home", Record::Launches)?, Vec::<String>::new());
        assert_eq!(sim.executions("left") + sim.executions("right"), 0);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending R01-E06"]
async fn recover_adapter_receipt() -> Result<(), Box<dyn std::error::Error>> {
    for point in ["before order", "after launch"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Configure("adapter", "SO"))?;
        sim.act("home", Action::Pin("t", "worker", "pro", "large"))?;
        sim.act("home", Action::CrashAt(point))?;
        sim.act("home", Action::Launch("t"))?;
        sim.partition("home", "worker");
        sim.restart("home");
        sim.act("home", Action::Replay("t"))?;
        assert_eq!(sim.executions("worker"), u32::from(point == "after launch"));
        sim.heal("home", "worker");
        sim.act("home", Action::Reconcile("t"))?;
        sim.act("home", Action::Replay("t"))?;
        assert_eq!(sim.history("home", Record::Attempts)?, ["t:1"]);
        assert_eq!(
            sim.history("worker", Record::Selection("t"))?,
            ["worker", "pro", "large"]
        );
        assert_eq!(sim.executions("worker"), 1);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending R01-E07"]
async fn reject_incompatible_adapter() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["no binding", "wrong pin", "foreign tailnet"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Configure("adapter", "SO"))?;
        sim.act("worker", Action::IdentityFault(fault))?;
        sim.act("home", Action::Pin("t", "worker", "pro", "large"))?;
        sim.act("home", Action::Launch("t"))?;
        assert_eq!(sim.history("home", Record::Refusals)?, [fault]);
        assert_eq!(
            sim.history("worker", Record::Disclosures)?,
            Vec::<String>::new()
        );
        assert_eq!(sim.history("home", Record::Launches)?, Vec::<String>::new());
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending R01-E13"]
async fn compare_entry_contracts() -> Result<(), Box<dyn std::error::Error>> {
    for entry in ["desktop", "headless"] {
        let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
        sim.act("view", Action::Attach(entry))?;
        sim.act("home", Action::Grant("t", "check"))?;
        sim.act("worker", Action::Invoke("t", "check"))?;
        sim.act("worker", Action::Invoke("t", "deploy"))?;
        sim.kill("home");
        sim.restart("home");
        sim.act("worker", Action::Replay("check"))?;
        assert_eq!(sim.history("home", Record::Effects)?, ["check"]);
        assert_eq!(sim.history("home", Record::Refusals)?, ["missing grant"]);
        assert_eq!(sim.history("home", Record::Held)?, ["deploy"]);
        assert_eq!(
            sim.history("home", Record::Journal("t"))?,
            ["started", "checked", "held"]
        );
    }
    Ok(())
}
