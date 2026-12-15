mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
async fn reconnect_sleeping_laptop() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("view", Role::Phone),
        ("standby", Role::Standby),
        ("worker", Role::Worker),
    ])
    .await?;
    sim.act("view", Action::Ask("app", "typed", "build"))?;
    sim.act("home", Action::Start("t", "worker"))?;
    sim.sleep_laptop("view");
    sim.act("worker", Action::AdvanceTask("t", "compiled"))?;
    sim.sync("standby").await?;
    sim.wake("view");
    sim.sync("view").await?;
    assert_eq!(sim.history("view", Record::Running)?, ["t"]);
    assert_eq!(
        sim.history("view", Record::Conversation("app"))?,
        ["typed", "build"]
    );
    assert_eq!(sim.history("view", Record::Progress("t"))?, ["compiled"]);
    assert_eq!(sim.history("home", Record::Writers)?, ["home"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn handoff_two_nodes() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("standby", Role::Standby)]).await?;
    sim.act("home", Action::Edit("state", "latest"))?;
    sim.act("home", Action::Handoff("standby"))?;
    assert_eq!(sim.history("standby", Record::File("state"))?, ["latest"]);
    assert_eq!(
        sim.history("standby", Record::AuthorityEvents)?,
        ["quiesce", "replicate", "fence:home", "activate:standby"]
    );
    assert_eq!(sim.history("standby", Record::PeakWriters)?, ["1"]);
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(sim.history("home", Record::Refusals)?, ["fenced"]);
    assert_eq!(sim.history("home", Record::Launches)?, Vec::<String>::new());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn require_manual_recovery() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("standby", Role::Standby)]).await?;
    sim.kill("home");
    sim.advance(std::time::Duration::from_secs(90)).await;
    assert_eq!(
        sim.history("standby", Record::Writers)?,
        Vec::<String>::new()
    );
    sim.act("standby", Action::ManualRecovery("unauthenticated"))?;
    assert_eq!(
        sim.history("standby", Record::Writers)?,
        Vec::<String>::new()
    );
    sim.act("standby", Action::Fence("home"))?;
    sim.act("standby", Action::ManualRecovery("confirmed"))?;
    assert_eq!(sim.history("standby", Record::Writers)?, ["standby"]);
    assert_eq!(sim.history("standby", Record::PeakWriters)?, ["1"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn block_unproven_fence() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("standby", Role::Standby)]).await?;
    sim.act("home", Action::Fault("lose fence ack"))?;
    sim.partition("home", "standby");
    sim.act("standby", Action::ManualRecovery("confirmed"))?;
    sim.advance(std::time::Duration::from_secs(120)).await;
    assert_eq!(
        sim.history("standby", Record::Writers)?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("standby", Record::Recovery("promotion"))?,
        ["verify fence"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn elect_data_majority() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("standby", Role::Standby), ("second", Role::Standby)]).await?;
    sim.act("home", Action::Start("t", "home"))?;
    sim.sync("standby").await?;
    sim.sync("second").await?;
    sim.kill("home");
    sim.advance(std::time::Duration::from_secs(60)).await;
    let writers = sim.history("standby", Record::Writers)?;
    assert_eq!(writers.len(), 1);
    assert_eq!(sim.history("second", Record::Writers)?, writers);
    assert!(["standby", "second"].contains(&writers[0].as_str()));
    assert_eq!(sim.history("standby", Record::Fenced)?, ["home"]);
    assert_eq!(
        sim.history("standby", Record::Votes)?,
        ["standby", "second"]
    );
    assert_eq!(sim.history("standby", Record::PeakWriters)?, ["1"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn elect_with_witness() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("standby", Role::Standby), ("witness", Role::Witness)]).await?;
    sim.act("home", Action::Approve("publish", "once"))?;
    sim.sync("standby").await?;
    sim.kill("home");
    sim.advance(std::time::Duration::from_secs(60)).await;
    assert_eq!(sim.history("standby", Record::Writers)?, ["standby"]);
    assert_eq!(
        sim.history("standby", Record::Votes)?,
        ["standby", "witness"]
    );
    assert_eq!(sim.history("standby", Record::Grants("publish"))?, ["once"]);
    assert_eq!(
        sim.history("witness", Record::Grants("publish"))?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("witness", Record::Tasks("global"))?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("standby", Record::Fenced)?, ["home"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn deny_minority_dispatch() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("standby", Role::Standby),
        ("second", Role::Standby),
        ("left", Role::Worker),
        ("right", Role::Worker),
        ("worker", Role::Worker),
    ])
    .await?;
    sim.partition("home", "standby");
    sim.partition("home", "second");
    sim.advance(std::time::Duration::from_secs(60)).await;
    sim.act("home", Action::Edit("state", "stale"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(sim.history("home", Record::Refusals)?, ["fenced", "fenced"]);
    assert_eq!(sim.history("home", Record::Launches)?, Vec::<String>::new());
    assert_eq!(
        sim.history("standby", Record::File("state"))?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("standby", Record::PeakWriters)?, ["1"]);
    assert_eq!(sim.executions("worker"), 0);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn require_all_acknowledged_data() -> Result<(), Box<dyn std::error::Error>> {
    for gap in ["task", "request", "approval", "consumption"] {
        let mut sim =
            support::fleet(&[("standby", Role::Standby), ("witness", Role::Witness)]).await?;
        sim.act("home", Action::Approve("deploy", "once"))?;
        sim.act("standby", Action::LoseRecord(gap))?;
        sim.kill("home");
        sim.act("standby", Action::Promote)?;
        assert_eq!(
            sim.history("standby", Record::Writers)?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("standby", Record::Recovery("promotion"))?,
            [gap]
        );
        assert_eq!(
            sim.history("standby", Record::Launches)?,
            Vec::<String>::new()
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn wait_for_eligible_candidate() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("standby", Role::Standby), ("second", Role::Standby)]).await?;
    sim.act("standby", Action::Fault("disk full"))?;
    sim.act("home", Action::Edit("state", "latest"))?;
    sim.sync("second").await?;
    sim.partition("standby", "second");
    sim.kill("home");
    sim.act("standby", Action::Promote)?;
    assert_eq!(
        sim.history("standby", Record::Writers)?,
        Vec::<String>::new()
    );
    sim.heal("standby", "second");
    sim.act("second", Action::Promote)?;
    assert_eq!(sim.history("second", Record::Writers)?, ["second"]);
    assert_eq!(sim.history("second", Record::File("state"))?, ["latest"]);
    assert_eq!(sim.history("second", Record::PeakWriters)?, ["1"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn race_candidates() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("standby", Role::Standby), ("second", Role::Standby)]).await?;
    sim.kill("home");
    sim.act("standby", Action::Fault("reorder votes"))?;
    sim.act("second", Action::Fault("duplicate votes"))?;
    sim.act("standby", Action::RaceElection("second"))?;
    let leaders = sim.history("standby", Record::Writers)?;
    assert_eq!(leaders.len(), 1);
    assert_eq!(sim.history("second", Record::Writers)?, leaders);
    assert_eq!(
        sim.history("standby", Record::Votes)?,
        ["standby", "second"]
    );
    assert_eq!(sim.history("standby", Record::PeakWriters)?, ["1"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn interrupt_fence_commit() -> Result<(), Box<dyn std::error::Error>> {
    for point in [
        "before fence commit",
        "after fence commit",
        "before dispatch",
    ] {
        let mut sim =
            support::fleet(&[("standby", Role::Standby), ("witness", Role::Witness)]).await?;
        sim.act("standby", Action::CrashAt(point))?;
        sim.act("home", Action::Handoff("standby"))?;
        sim.restart("standby");
        sim.act("standby", Action::Reconcile("promotion"))?;
        assert_eq!(sim.history("standby", Record::PeakWriters)?, ["1"]);
        assert_eq!(
            sim.history("standby", Record::AuthorityEvents)?,
            ["fence:home", "activate:standby"]
        );
        assert_eq!(sim.history("standby", Record::Writers)?, ["standby"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reject_old_generation() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("standby", Role::Standby),
        ("witness", Role::Witness),
        ("worker", Role::Worker),
    ])
    .await?;
    sim.partition("home", "standby");
    sim.partition("home", "witness");
    sim.act("standby", Action::Promote)?;
    sim.act("standby", Action::Edit("state", "latest"))?;
    sim.heal("home", "standby");
    sim.heal("home", "witness");
    sim.act("home", Action::Replay("old write"))?;
    sim.act("home", Action::Replay("old order"))?;
    sim.sync("worker").await?;
    assert_eq!(
        sim.history("standby", Record::Refusals)?,
        ["stale", "stale"]
    );
    assert_eq!(sim.history("home", Record::File("state"))?, ["latest"]);
    assert_eq!(sim.history("standby", Record::File("state"))?, ["latest"]);
    assert_eq!(sim.executions("worker"), 0);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn hold_equal_generation() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("standby", Role::Standby), ("worker", Role::Worker)]).await?;
    sim.act("home", Action::Claim("epoch7"))?;
    sim.act("standby", Action::Claim("epoch7"))?;
    sim.act("worker", Action::Invoke("t", "publish"))?;
    assert_eq!(
        sim.history("worker", Record::Effects)?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("home", Record::Held)?, ["publish"]);
    sim.act("home", Action::Select("standby"))?;
    sim.act("worker", Action::Replay("publish"))?;
    assert_eq!(
        sim.history("worker", Record::Effects)?,
        Vec::<String>::new()
    );
    sim.act("standby", Action::Fence("home"))?;
    sim.act("worker", Action::Replay("publish"))?;
    assert_eq!(sim.history("worker", Record::Effects)?, ["publish"]);
    assert_eq!(sim.history("standby", Record::Writers)?, ["standby"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reconcile_leader_effect() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("standby", Role::Standby),
        ("second", Role::Standby),
        ("worker", Role::Worker),
        ("service", Role::Worker),
    ])
    .await?;
    sim.act("home", Action::Approve("export", "once"))?;
    sim.act("home", Action::CrashAt("after effect"))?;
    sim.act("worker", Action::Invoke("t", "export"))?;
    sim.act("standby", Action::Promote)?;
    assert_eq!(sim.history("standby", Record::Held)?, ["export"]);
    sim.act("standby", Action::Reconcile("export"))?;
    sim.act("worker", Action::Replay("export"))?;
    assert_eq!(sim.history("service", Record::Effects)?, ["export"]);
    assert_eq!(sim.history("standby", Record::Completed)?, ["export"]);
    assert_eq!(sim.history("standby", Record::Consumed)?, ["export"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn exclude_invalid_votes() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["revoked", "wrong pin", "foreign tailnet", "incompatible"] {
        let mut sim =
            support::fleet(&[("standby", Role::Standby), ("witness", Role::Witness)]).await?;
        sim.act("witness", Action::IdentityFault(fault))?;
        sim.kill("home");
        sim.act("witness", Action::Replay("vote"))?;
        sim.act("standby", Action::Promote)?;
        assert_eq!(sim.history("standby", Record::Votes)?, ["standby"]);
        assert_eq!(
            sim.history("standby", Record::Writers)?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("witness", Record::Disclosures)?,
            Vec::<String>::new()
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn revoke_queued_order() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("standby", Role::Standby),
        ("witness", Role::Witness),
        ("worker", Role::Worker),
    ])
    .await?;
    sim.act("home", Action::Approve("export", "once"))?;
    sim.partition("home", "worker");
    sim.act("home", Action::Revoke("export"))?;
    sim.sync("standby").await?;
    sim.kill("home");
    sim.act("standby", Action::Promote)?;
    sim.act("worker", Action::Replay("export"))?;
    assert_eq!(sim.history("standby", Record::Refusals)?, ["revoked"]);
    assert_eq!(
        sim.history("standby", Record::Launches)?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("worker", Record::Effects)?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn stale_replica_cannot_restore_spent_grant() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("standby", Role::Standby),
        ("second", Role::Standby),
        ("worker", Role::Worker),
    ])
    .await?;
    sim.act("home", Action::Approve("export", "once"))?;
    sim.sync("second").await?;
    sim.partition("home", "second");
    sim.act("home", Action::Consume("export"))?;
    assert_eq!(sim.history("home", Record::Consumed)?, ["export"]);
    sim.kill("home");
    sim.act("second", Action::Promote)?;
    assert_eq!(
        sim.history("second", Record::Writers)?,
        Vec::<String>::new()
    );
    sim.act("standby", Action::Promote)?;
    assert_eq!(sim.history("second", Record::Writers)?, ["standby"]);
    sim.act("worker", Action::Replay("export"))?;
    assert_eq!(sim.history("standby", Record::Refusals)?, ["spent"]);
    assert_eq!(sim.history("standby", Record::Consumed)?, ["export"]);
    assert_eq!(
        sim.history("standby", Record::Launches)?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn fence_worker_start_after_handoff() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("standby", Role::Standby), ("worker", Role::Worker)]).await?;
    sim.act("home", Action::Edit("state", "latest"))?;
    sim.partition("home", "worker");
    assert!(sim.sync("worker").await.is_err());
    sim.act("home", Action::Handoff("standby"))?;
    assert_eq!(sim.history("standby", Record::Writers)?, ["standby"]);
    sim.act("home", Action::Start("stale", "worker"))?;
    sim.heal("home", "worker");
    sim.sync("worker").await?;
    assert_eq!(
        sim.history("worker", Record::Running)?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("home", Record::Refusals)?, ["fenced"]);
    assert_eq!(sim.executions("worker"), 0);
    sim.act("standby", Action::Start("fresh", "worker"))?;
    sim.sync("worker").await?;
    assert_eq!(sim.history("worker", Record::Running)?, ["fresh"]);
    sim.sync("worker").await?;
    assert_eq!(sim.executions("worker"), 1);
    assert_eq!(sim.history("standby", Record::PeakWriters)?, ["1"]);
    Ok(())
}
