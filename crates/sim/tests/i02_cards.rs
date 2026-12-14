mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
#[ignore = "pending I02-E07"]
async fn record_seen_revision() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("tablet", Role::Phone)]).await?;
    sim.act("home", Action::Publish("card", "3"))?;
    sim.sync("view").await?;
    sim.partition("home", "view");
    sim.act("view", Action::Seen("card", "3"))?;
    sim.act("home", Action::Publish("card", "4"))?;
    sim.heal("home", "view");
    sim.sync("view").await?;
    assert_eq!(sim.history("home", Record::Receipts("view"))?, ["card:3"]);
    assert_eq!(
        sim.history("home", Record::Receipts("tablet"))?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("view", Record::Unread)?, ["card:4"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I02-E08"]
async fn race_card_answers() -> Result<(), Box<dyn std::error::Error>> {
    for point in ["before commit", "after commit before push"] {
        let mut sim = support::fleet(&[("view", Role::Phone), ("tablet", Role::Phone)]).await?;
        sim.act("home", Action::Publish("card", "3"))?;
        sim.act("home", Action::CrashAt(point))?;
        sim.act(
            "home",
            Action::RaceAnswers("card:3", "view:yes", "tablet:no"),
        )?;
        sim.restart("home");
        sim.act("view", Action::Replay("card:3"))?;
        sim.act("tablet", Action::Replay("card:3"))?;
        sim.sync("view").await?;
        sim.sync("tablet").await?;
        let decisions = sim.history("home", Record::Decisions)?;
        assert!(
            [["card:3:yes"], ["card:3:no"]]
                .iter()
                .any(|choice| decisions == *choice)
        );
        assert_eq!(sim.history("home", Record::Effects)?, decisions);
        assert_eq!(sim.history("view", Record::Decisions)?, decisions);
        assert_eq!(sim.history("tablet", Record::Decisions)?, decisions);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I02-E09"]
async fn reject_old_card_action() -> Result<(), Box<dyn std::error::Error>> {
    for reason in ["scope changed", "revoked"] {
        let mut sim = support::fleet(&[("view", Role::Phone), ("tablet", Role::Phone)]).await?;
        sim.act("home", Action::Publish("card", "1"))?;
        sim.partition("home", "view");
        sim.act("view", Action::Answer("card:1", "yes"))?;
        sim.act("home", Action::Restrict("view", reason))?;
        sim.act("home", Action::Publish("card", "2"))?;
        sim.heal("home", "view");
        sim.act("view", Action::Replay("card:1"))?;
        sim.sync("tablet").await?;
        assert_eq!(sim.history("home", Record::Refusals)?, [reason]);
        assert_eq!(sim.history("home", Record::Effects)?, Vec::<String>::new());
        assert_eq!(sim.history("tablet", Record::Unread)?, ["card:2"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I02-E16"]
async fn isolate_view_receipts() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["wrong pin", "foreign tailnet"] {
        let mut sim = support::fleet(&[("view", Role::Phone), ("tablet", Role::Phone)]).await?;
        sim.act("home", Action::Publish("card", "3"))?;
        sim.act("view", Action::Seen("card", "3"))?;
        sim.act("tablet", Action::IdentityFault(fault))?;
        sim.act("tablet", Action::Seen("card", "3"))?;
        sim.act("tablet", Action::Answer("card:3", "yes"))?;
        assert_eq!(sim.history("home", Record::Receipts("view"))?, ["card:3"]);
        assert_eq!(
            sim.history("home", Record::Receipts("tablet"))?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("home", Record::Decisions)?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("tablet", Record::Disclosures)?,
            Vec::<String>::new()
        );
    }
    Ok(())
}
