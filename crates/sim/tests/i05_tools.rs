mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
async fn isolate_task_browsers() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Start("a", "left"))?;
    sim.act("home", Action::Start("b", "right"))?;
    sim.act("home", Action::Grant("a", "private site"))?;
    sim.act("left", Action::Browse("a", "private site"))?;
    sim.act("right", Action::Browse("b", "private site"))?;
    assert_eq!(sim.history("left", Record::Cookies("a"))?, ["private site"]);
    assert_eq!(
        sim.history("right", Record::Cookies("b"))?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("right", Record::Frames("a"))?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("left", Record::Frames("b"))?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("home", Record::Refusals)?, ["sign in"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn race_control_return() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("view", Role::Phone),
        ("worker", Role::Worker),
        ("tablet", Role::Phone),
    ])
    .await?;
    sim.act("worker", Action::Browse("a", "public"))?;
    sim.act("worker", Action::QueueInput("a", "agent"))?;
    sim.act("view", Action::Take("a"))?;
    sim.partition("home", "view");
    sim.act("worker", Action::Deliver("a"))?;
    sim.act("tablet", Action::Return("a"))?;
    assert_eq!(
        sim.history("worker", Record::Inputs("a"))?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("home", Record::Owner("a"))?, ["view"]);
    sim.heal("home", "view");
    sim.act("view", Action::Return("a"))?;
    sim.act("worker", Action::QueueInput("a", "resumed"))?;
    sim.act("worker", Action::Deliver("a"))?;
    assert_eq!(sim.history("worker", Record::Inputs("a"))?, ["resumed"]);
    assert_eq!(sim.history("home", Record::Owner("a"))?, ["worker"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn verify_artifact_copy() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["duplicate chunk", "corrupt chunk"] {
        let mut sim = support::fleet(&[("worker", Role::Worker), ("view", Role::Phone)]).await?;
        sim.act("worker", Action::Edit("file", "abcdef"))?;
        sim.act("worker", Action::Fault(fault))?;
        sim.act("worker", Action::Copy("file", "t"))?;
        sim.act("view", Action::OpenFile("t"))?;
        if fault == "corrupt chunk" {
            assert_eq!(
                sim.history("view", Record::File("t"))?,
                Vec::<String>::new()
            );
            assert_eq!(sim.history("home", Record::Refusals)?, ["integrity"]);
        } else {
            assert_eq!(sim.history("view", Record::File("t"))?, ["abcdef"]);
        }
        assert_eq!(
            sim.history("view", Record::File("other"))?,
            Vec::<String>::new()
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn resume_interrupted_copy() -> Result<(), Box<dyn std::error::Error>> {
    for point in [
        "partition mid-copy",
        "disk full",
        "before publish",
        "after publish",
    ] {
        let mut sim = support::fleet(&[("worker", Role::Worker), ("view", Role::Phone)]).await?;
        sim.act("home", Action::Edit("file", "old"))?;
        sim.act("worker", Action::Edit("file", "new"))?;
        sim.act("home", Action::CrashAt(point))?;
        sim.act("worker", Action::Copy("file", "t"))?;
        sim.restart("home");
        if point == "after publish" {
            assert_eq!(sim.history("home", Record::File("file"))?, ["new"]);
        } else {
            assert_eq!(sim.history("home", Record::File("file"))?, ["old"]);
        }
        sim.act("worker", Action::Replay("t"))?;
        sim.act("view", Action::OpenFile("t"))?;
        assert_eq!(sim.history("view", Record::File("t"))?, ["new"]);
        assert_eq!(sim.history("home", Record::Effects)?, ["publish:t"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reject_foreign_artifact() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["revoked", "foreign tailnet"] {
        let mut sim = support::fleet(&[("worker", Role::Worker), ("view", Role::Phone)]).await?;
        sim.act("worker", Action::Edit("file", "secret"))?;
        sim.act("worker", Action::Copy("file", "t"))?;
        sim.act("view", Action::IdentityFault(fault))?;
        sim.act("view", Action::OpenFile("t"))?;
        assert_eq!(sim.history("home", Record::Refusals)?, [fault]);
        assert_eq!(
            sim.history("view", Record::File("t"))?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("view", Record::Disclosures)?,
            Vec::<String>::new()
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn return_after_restart_discards_old_browser_input() -> Result<(), Box<dyn std::error::Error>>
{
    let mut sim = support::fleet(&[("worker", Role::Worker), ("phone", Role::Phone)]).await?;
    sim.act("worker", Action::Browse("a", "public"))?;
    sim.act("worker", Action::QueueInput("a", "stale click"))?;
    sim.act("phone", Action::Take("a"))?;
    sim.kill("home");
    sim.restart("home");
    assert_eq!(sim.history("home", Record::Owner("a"))?, ["phone"]);
    sim.act("worker", Action::QueueInput("a", "while held"))?;
    sim.act("phone", Action::Return("a"))?;
    sim.act("worker", Action::QueueInput("a", "fresh click"))?;
    sim.act("worker", Action::Deliver("a"))?;
    sim.act("worker", Action::Deliver("a"))?;
    assert_eq!(sim.history("worker", Record::Inputs("a"))?, ["fresh click"]);
    assert_eq!(sim.history("home", Record::Owner("a"))?, ["worker"]);
    Ok(())
}
