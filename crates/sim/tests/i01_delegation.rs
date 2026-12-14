mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
#[ignore = "pending I01-E02"]
async fn retain_both_asks() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
    sim.act("view", Action::Ask("A", "typed", "fix"))?;
    sim.act("view", Action::Ask("B", "recorded", "plan"))?;
    sim.sync("worker").await?;
    sim.kill("home");
    sim.restart("home");
    sim.sync("view").await?;
    assert_eq!(sim.history("home", Record::Tasks("A"))?, ["t1"]);
    assert_eq!(sim.history("home", Record::Tasks("B"))?, ["t2"]);
    assert_eq!(
        sim.history("view", Record::Conversation("A"))?,
        ["typed", "fix"]
    );
    assert_eq!(
        sim.history("view", Record::Conversation("B"))?,
        ["recorded", "plan"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I01-E06"]
async fn isolate_parallel_edits() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Slots("left", "1"))?;
    sim.act("home", Action::Slots("right", "1"))?;
    sim.act("home", Action::Batch("a,b,c"))?;
    sim.act("left", Action::Edit("main.rs", "first"))?;
    sim.act("right", Action::Edit("main.rs", "second"))?;
    assert_eq!(sim.history("left", Record::File("main.rs"))?, ["first"]);
    assert_eq!(sim.history("right", Record::File("main.rs"))?, ["second"]);
    assert_eq!(sim.history("home", Record::Running)?, ["a", "b"]);
    assert_eq!(sim.history("home", Record::Queue)?, ["c"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I01-E07"]
async fn steer_durable_inbox() -> Result<(), Box<dyn std::error::Error>> {
    for point in ["before delivery", "after delivery"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Start("t", "worker"))?;
        sim.partition("home", "worker");
        sim.act("home", Action::Steer("t", "one"))?;
        sim.act("home", Action::Steer("t", "two"))?;
        sim.act("worker", Action::CrashAt(point))?;
        sim.heal("home", "worker");
        sim.act("home", Action::Deliver("t"))?;
        sim.restart("worker");
        sim.act("home", Action::Deliver("t"))?;
        assert_eq!(sim.history("worker", Record::Inbox("t"))?, ["one", "two"]);
        assert_eq!(sim.history("home", Record::Queue)?, Vec::<String>::new());
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I01-E08"]
async fn resume_matching_reply() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("view", Role::Phone),
        ("tablet", Role::Phone),
        ("worker", Role::Worker),
    ])
    .await?;
    sim.act("home", Action::Start("a", "worker"))?;
    sim.act("worker", Action::Block("a", "step2"))?;
    sim.act("view", Action::Reply("a", "old"))?;
    sim.act("tablet", Action::Reply("b", "step2"))?;
    assert_eq!(sim.history("worker", Record::Blocked("a"))?, ["step2"]);
    assert_eq!(
        sim.history("worker", Record::Resumes("a"))?,
        Vec::<String>::new()
    );
    sim.act("view", Action::Reply("a", "step2"))?;
    sim.act("tablet", Action::Reply("a", "step2"))?;
    assert_eq!(sim.history("worker", Record::Resumes("a"))?, ["step2"]);
    assert_eq!(
        sim.history("home", Record::Refusals)?,
        ["stale", "wrong task", "answered"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I01-E11"]
async fn recover_interrupted_turns() -> Result<(), Box<dyn std::error::Error>> {
    for actor in ["home", "worker"] {
        for available in [true, false] {
            let mut sim =
                support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
            sim.act("home", Action::Start("t", "worker"))?;
            sim.act(actor, Action::Turn("t", "draft"))?;
            sim.kill(actor);
            if !available {
                sim.act("view", Action::ExpireSession(actor))?;
            }
            sim.restart(actor);
            sim.sync("view").await?;
            assert_eq!(
                sim.history("home", Record::Completed)?,
                Vec::<String>::new()
            );
            if available {
                assert_eq!(sim.history("view", Record::Conversation("t"))?, ["draft"]);
            } else {
                assert_eq!(
                    sim.history("view", Record::Recovery("t"))?,
                    ["session expired", "reconstruct"]
                );
            }
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I01-E15"]
async fn reject_stale_steering() -> Result<(), Box<dyn std::error::Error>> {
    for reason in ["revoked", "unsupported"] {
        let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
        sim.act("home", Action::Start("t", "worker"))?;
        sim.partition("home", "view");
        sim.act("view", Action::Steer("t", "stale"))?;
        sim.act("home", Action::SwitchModel("t", "next"))?;
        sim.act("home", Action::Restrict("view", reason))?;
        sim.heal("home", "view");
        sim.act("view", Action::Replay("t"))?;
        assert_eq!(sim.history("home", Record::Refusals)?, [reason]);
        assert_eq!(
            sim.history("worker", Record::Inbox("t"))?,
            Vec::<String>::new()
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I01-E16"]
async fn deny_foreign_inbox() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["wrong pin", "foreign tailnet"] {
        let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
        sim.act("home", Action::Start("t", "worker"))?;
        sim.act("view", Action::IdentityFault(fault))?;
        sim.act("view", Action::Steer("t", "injected"))?;
        sim.act("view", Action::OpenHistory("t"))?;
        assert_eq!(
            sim.history("worker", Record::Inbox("t"))?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("view", Record::Disclosures)?,
            Vec::<String>::new()
        );
        assert_eq!(sim.history("home", Record::Refusals)?, [fault, fault]);
    }
    Ok(())
}
