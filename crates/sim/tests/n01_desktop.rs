mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
async fn replace_internal_sessions() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
    for tab in ["global", "A", "B"] {
        sim.act("view", Action::Ask(tab, "typed", tab))?;
        sim.act("view", Action::Draft(tab, tab))?;
        sim.act("view", Action::Instruct(tab, tab))?;
        sim.act("view", Action::Select(tab))?;
    }
    sim.kill("home");
    sim.restart("home");
    sim.act("home", Action::ReplaceSession("A"))?;
    sim.sync("view").await?;
    assert_eq!(sim.history("view", Record::Focus)?, ["B"]);
    let mut ids = std::collections::BTreeSet::new();
    for tab in ["global", "A", "B"] {
        sim.act("view", Action::Select(tab))?;
        assert_eq!(
            sim.history("view", Record::Conversation(tab))?,
            ["typed", tab]
        );
        assert_eq!(sim.history("view", Record::Draft(tab))?, [tab]);
        assert_eq!(sim.history("view", Record::Instructions(tab))?, [tab]);
        let session = sim.history("home", Record::Session(tab))?;
        assert_eq!(session.len(), 1);
        assert!(ids.insert(session));
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N01-E05"]
async fn dispatch_authorized_brief() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
    sim.act("view", Action::CreateProject("A", "alpha"))?;
    sim.act("view", Action::CreateProject("B", "beta"))?;
    sim.act("view", Action::CreateProject("C", "private"))?;
    sim.act("view", Action::Instruct("B", "local"))?;
    sim.act("home", Action::Grant("B", "check"))?;
    sim.act("home", Action::Restrict("C", "denied"))?;
    sim.act("view", Action::Brief("global"))?;
    assert_eq!(sim.history("view", Record::Brief)?, ["A:alpha", "B:beta"]);
    sim.act("view", Action::Dispatch("B", "t"))?;
    assert_eq!(sim.history("home", Record::Tasks("B"))?, ["t"]);
    assert_eq!(sim.history("worker", Record::Instructions("t"))?, ["local"]);
    assert_eq!(sim.history("worker", Record::Grants("t"))?, ["check"]);
    assert_eq!(
        sim.history("view", Record::Disclosures)?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N01-E06"]
async fn revoke_between_brief_dispatch() -> Result<(), Box<dyn std::error::Error>> {
    for change in ["revoked", "destination changed"] {
        let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
        sim.act("view", Action::Brief("global"))?;
        sim.act("home", Action::Restrict("B", change))?;
        sim.act("view", Action::Dispatch("B", "t"))?;
        assert_eq!(sim.history("home", Record::Refusals)?, [change]);
        assert_eq!(sim.history("home", Record::Launches)?, Vec::<String>::new());
        assert_eq!(
            sim.history("worker", Record::Grants("t"))?,
            Vec::<String>::new()
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N01-E07"]
async fn follow_notification_back() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
    sim.act("home", Action::Start("t", "worker"))?;
    sim.act("view", Action::Close("B"))?;
    sim.act("view", Action::Select("A"))?;
    sim.act("view", Action::Draft("A", "unsent"))?;
    sim.act("worker", Action::Block("t", "decision"))?;
    sim.act("view", Action::Follow("B", "t", "decision"))?;
    assert_eq!(sim.history("view", Record::Focus)?, ["B", "t", "decision"]);
    sim.act("view", Action::Back)?;
    assert_eq!(sim.history("view", Record::Focus)?, ["A", "composer"]);
    assert_eq!(sim.history("view", Record::Draft("A"))?, ["unsent"]);
    assert_eq!(sim.history("home", Record::Blocked("t"))?, ["decision"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N01-E08"]
async fn stale_notification() -> Result<(), Box<dyn std::error::Error>> {
    for (event, expected) in [("resolved", "answered"), ("removed", "unavailable")] {
        let mut sim = support::fleet(&[("view", Role::Phone), ("tablet", Role::Phone)]).await?;
        sim.act("home", Action::Publish("decision", "1"))?;
        sim.act("tablet", Action::Resolve("decision", event))?;
        sim.act("view", Action::Follow("B", "t", "decision"))?;
        assert_eq!(sim.history("view", Record::Notice)?, [expected]);
        assert_eq!(sim.history("home", Record::Effects)?, Vec::<String>::new());
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N01-E20"]
async fn reject_foreign_notice() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["wrong pin", "foreign tailnet"] {
        let mut sim = support::fleet(&[("view", Role::Phone)]).await?;
        sim.act("home", Action::IdentityFault(fault))?;
        sim.act("home", Action::Publish("private", "1"))?;
        sim.act("view", Action::Follow("B", "t", "private"))?;
        assert_eq!(
            sim.history("view", Record::Disclosures)?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("view", Record::Conversation("B"))?,
            Vec::<String>::new()
        );
        assert_eq!(sim.history("home", Record::Effects)?, Vec::<String>::new());
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N01-E21"]
async fn reject_incompatible_dispatch() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
    sim.act("worker", Action::Fault("unsupported grants"))?;
    sim.act("view", Action::Dispatch("B", "t"))?;
    assert_eq!(sim.history("home", Record::Tasks("B"))?, ["t"]);
    assert_eq!(sim.history("home", Record::Queue)?, ["t"]);
    assert_eq!(
        sim.history("home", Record::Refusals)?,
        ["unsupported grants"]
    );
    assert_eq!(sim.history("home", Record::Launches)?, Vec::<String>::new());
    Ok(())
}
