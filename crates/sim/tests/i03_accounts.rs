mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
#[ignore = "pending I03-E03"]
async fn restrict_account_hosts() -> Result<(), Box<dyn std::error::Error>> {
    for change in ["disabled", "removed"] {
        let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
        sim.act("home", Action::Account("pro", "left"))?;
        sim.act("home", Action::Pin("t", "left", "pro", "large"))?;
        sim.act("home", Action::Prepare("t"))?;
        sim.act("home", Action::Restrict("pro", change))?;
        sim.act("home", Action::Launch("t"))?;
        assert_eq!(sim.history("home", Record::Queue)?, ["t"]);
        assert_eq!(sim.history("home", Record::Refusals)?, [change]);
        assert_eq!(sim.history("home", Record::Launches)?, Vec::<String>::new());
        assert_eq!(sim.executions("left") + sim.executions("right"), 0);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I03-E08"]
async fn race_spent_answer() -> Result<(), Box<dyn std::error::Error>> {
    for point in ["before commit", "after commit"] {
        let mut sim = support::fleet(&[
            ("view", Role::Phone),
            ("tablet", Role::Phone),
            ("worker", Role::Worker),
        ])
        .await?;
        sim.act("home", Action::Hold("t", "spent"))?;
        sim.act("home", Action::CrashAt(point))?;
        sim.act(
            "home",
            Action::RaceAnswers("t", "view:continue", "tablet:continue"),
        )?;
        sim.restart("home");
        sim.act("view", Action::Replay("t"))?;
        sim.act("tablet", Action::Replay("t"))?;
        sim.sync("worker").await?;
        assert_eq!(sim.history("home", Record::Decisions)?, ["t:continue"]);
        assert_eq!(sim.history("home", Record::Launches)?, ["t"]);
        assert_eq!(sim.executions("worker"), 1);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I03-E10"]
async fn order_quota_resets() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Quota("pro", "old", "30"))?;
    sim.partition("home", "right");
    sim.act("home", Action::Quota("pro", "reset", "100"))?;
    sim.act("left", Action::Spend("pro", "a", "40"))?;
    sim.heal("home", "right");
    sim.act("right", Action::Quota("pro", "old", "30"))?;
    sim.act("right", Action::Spend("pro", "b", "10"))?;
    sim.act("left", Action::Replay("a"))?;
    assert_eq!(sim.history("home", Record::Remaining("pro"))?, ["50"]);
    assert_eq!(sim.history("home", Record::Charges("pro"))?, ["a", "b"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I03-E14"]
async fn reject_foreign_reader() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["wrong pin", "foreign tailnet", "incompatible reader"] {
        let mut sim = support::fleet(&[("reader", Role::Worker), ("worker", Role::Worker)]).await?;
        sim.act("home", Action::Hold("t", "unknown quota"))?;
        sim.act("reader", Action::IdentityFault(fault))?;
        sim.act("reader", Action::Quota("pro", "now", "100"))?;
        sim.act("home", Action::Launch("t"))?;
        assert_eq!(sim.history("home", Record::Remaining("pro"))?, ["unknown"]);
        assert_eq!(sim.history("home", Record::Queue)?, ["t"]);
        assert_eq!(sim.history("home", Record::Launches)?, Vec::<String>::new());
    }
    Ok(())
}
