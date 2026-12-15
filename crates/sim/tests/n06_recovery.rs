mod support;
use orbist_protocol::Role;
use orbist_sim::Sim;
use orbist_sim::journey::{Action, Backend, Record};

#[tokio::test(start_paused = true)]
async fn restore_git_dirty_tree() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker), ("standby", Role::Standby)]).await?;
    sim.act("worker", Action::Workspace("git", "base"))?;
    sim.act("worker", Action::Edit("obsolete", "old"))?;
    sim.act("worker", Action::Commit("base"))?;
    sim.act("worker", Action::Edit("staged", "s"))?;
    sim.act("worker", Action::Stage("staged"))?;
    sim.act("worker", Action::Edit("source", "dirty"))?;
    sim.act("worker", Action::Edit("new", "added"))?;
    sim.act("worker", Action::Delete("obsolete"))?;
    sim.act("worker", Action::Checkpoint("turn"))?;
    sim.kill("worker");
    sim.act("standby", Action::Restore("latest"))?;
    assert_eq!(sim.history("standby", Record::File("staged"))?, ["s"]);
    assert_eq!(sim.history("standby", Record::File("source"))?, ["dirty"]);
    assert_eq!(sim.history("standby", Record::File("new"))?, ["added"]);
    assert_eq!(
        sim.history("standby", Record::File("obsolete"))?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("standby", Record::Staged)?, ["staged"]);
    assert_eq!(sim.history("standby", Record::Transfer)?, ["git", "delta"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn restore_folder_deltas() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker), ("standby", Role::Standby)]).await?;
    sim.act("worker", Action::Workspace("folder", "base"))?;
    sim.act("worker", Action::Edit("obsolete", "old"))?;
    sim.act("worker", Action::Edit("before", "original"))?;
    sim.act("worker", Action::Checkpoint("turn"))?;
    sim.act("worker", Action::Rename("before", "after"))?;
    sim.act("worker", Action::Edit("staged", "s"))?;
    sim.act("worker", Action::Edit("source", "dirty"))?;
    sim.act("worker", Action::Edit("new", "added"))?;
    sim.act("worker", Action::Delete("obsolete"))?;
    sim.act("worker", Action::Checkpoint("turn"))?;
    sim.kill("worker");
    sim.act("standby", Action::Restore("latest"))?;
    assert_eq!(sim.history("standby", Record::File("staged"))?, ["s"]);
    assert_eq!(sim.history("standby", Record::File("source"))?, ["dirty"]);
    assert_eq!(sim.history("standby", Record::File("new"))?, ["added"]);
    assert_eq!(
        sim.history("standby", Record::File("obsolete"))?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("standby", Record::File("before"))?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("standby", Record::File("after"))?, ["original"]);
    assert_eq!(
        sim.history("standby", Record::Transfer)?,
        ["snapshot", "delta"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reject_wrong_delta_base() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["reordered", "duplicate", "corrupt", "wrong base"] {
        let mut sim =
            support::fleet(&[("worker", Role::Worker), ("standby", Role::Standby)]).await?;
        sim.act("worker", Action::Edit("src", "v1"))?;
        sim.act("worker", Action::Checkpoint("turn"))?;
        sim.act("worker", Action::Edit("src", "v2"))?;
        sim.act("worker", Action::Fault(fault))?;
        sim.act("worker", Action::Checkpoint("turn"))?;
        sim.act("standby", Action::Restore("latest"))?;
        let restored = sim.history("standby", Record::File("src"))?;
        assert!(restored == ["v1"] || restored == ["v2"]);
        assert_eq!(sim.history("standby", Record::LastConfirmed)?, restored);
        sim.act("worker", Action::Checkpoint("full"))?;
        sim.act("standby", Action::Restore("latest"))?;
        assert_eq!(sim.history("standby", Record::File("src"))?, ["v2"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn adapt_before_sleep() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker), ("standby", Role::Standby)]).await?;
    sim.act("worker", Action::Edit("src", "v1"))?;
    sim.act("worker", Action::Checkpoint("turn"))?;
    sim.act("worker", Action::Edit("src", "v2"))?;
    sim.act("worker", Action::Edit("src", "v3"))?;
    sim.act("worker", Action::Checkpoint("sleep"))?;
    sim.sleep_laptop("worker");
    sim.act("standby", Action::Restore("latest"))?;
    assert_eq!(sim.history("standby", Record::File("src"))?, ["v3"]);
    assert_eq!(sim.history("standby", Record::Checkpoints)?, ["v1", "v3"]);
    sim.wake("worker");
    sim.partition("standby", "worker");
    sim.act("worker", Action::Edit("src", "v4"))?;
    sim.act("worker", Action::Checkpoint("sleep"))?;
    sim.sleep_laptop("worker");
    assert_eq!(sim.history("standby", Record::LastConfirmed)?, ["v3"]);
    Ok(())
}

#[tokio::test]
async fn measure_recoverable_lag() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("ORBIST_TAILNET").as_deref() != Ok("1") {
        return Ok(());
    }
    let mut sim = Sim::live(Backend::System)?;
    sim.pair("worker").await?;
    sim.pair("standby").await?;
    for edit in ["one", "two", "three"] {
        let start = std::time::Instant::now();
        sim.act("worker", Action::Edit("src", edit))?;
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                sim.sync("standby").await?;
                sim.act("standby", Action::Restore("latest"))?;
                if sim.history("standby", Record::File("src"))? == [edit] {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Ok::<(), Box<dyn std::error::Error>>(())
        })
        .await??;
        let elapsed = start.elapsed();
        println!("{edit} recoverable after {elapsed:?}");
        assert!(elapsed <= std::time::Duration::from_secs(10));
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn protect_previous_checkpoint() -> Result<(), Box<dyn std::error::Error>> {
    for point in ["disk full", "before commit", "after commit"] {
        let mut sim =
            support::fleet(&[("worker", Role::Worker), ("standby", Role::Standby)]).await?;
        sim.act("worker", Action::Edit("src", "v1"))?;
        sim.act("worker", Action::Checkpoint("turn"))?;
        sim.act("standby", Action::CrashAt(point))?;
        sim.act("worker", Action::Edit("src", "v2"))?;
        sim.act("worker", Action::Checkpoint("turn"))?;
        sim.restart("standby");
        sim.act("standby", Action::Restore("latest"))?;
        let expected = if point == "after commit" { "v2" } else { "v1" };
        assert_eq!(sim.history("standby", Record::File("src"))?, [expected]);
        assert_eq!(sim.history("standby", Record::LastConfirmed)?, [expected]);
        sim.act("standby", Action::Restore("v1"))?;
        assert_eq!(sim.history("standby", Record::File("src"))?, ["v1"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn refuse_context_transfer() -> Result<(), Box<dyn std::error::Error>> {
    for reason in ["revoked", "wrong pin", "foreign tailnet"] {
        let mut sim =
            support::fleet(&[("standby", Role::Standby), ("provider", Role::Worker)]).await?;
        sim.act("home", Action::Edit("private", "canary"))?;
        sim.act("home", Action::Approve("transfer", "once"))?;
        sim.act("standby", Action::IdentityFault(reason))?;
        sim.act("home", Action::Checkpoint("turn"))?;
        sim.act("standby", Action::Invoke("t", "transfer"))?;
        assert_eq!(
            sim.history("standby", Record::Disclosures)?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("standby", Record::File("private"))?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("provider", Record::Disclosures)?,
            Vec::<String>::new()
        );
        assert_eq!(sim.history("home", Record::Refusals)?, [reason]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn negotiate_checkpoint_version() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("standby", Role::Standby)]).await?;
    sim.act("home", Action::Edit("src", "v2"))?;
    sim.act("standby", Action::Fault("unsupported delta"))?;
    sim.act("home", Action::Checkpoint("turn"))?;
    if sim.history("home", Record::Acknowledged)?.is_empty() {
        assert_eq!(sim.history("home", Record::Held)?, ["checkpoint"]);
    } else {
        assert_eq!(sim.history("standby", Record::Transfer)?, ["snapshot"]);
        sim.act("standby", Action::Restore("latest"))?;
        assert_eq!(sim.history("standby", Record::File("src"))?, ["v2"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn delay_request_ack() -> Result<(), Box<dyn std::error::Error>> {
    for item in ["request", "approval"] {
        let mut sim =
            support::fleet(&[("standby", Role::Standby), ("witness", Role::Witness)]).await?;
        sim.partition("home", "standby");
        sim.act("home", Action::Record(item, "t"))?;
        sim.sync("witness").await?;
        assert_eq!(
            sim.history("home", Record::Acknowledged)?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("witness", Record::Replicated)?,
            Vec::<String>::new()
        );
        sim.heal("home", "standby");
        sim.sync("standby").await?;
        assert_eq!(sim.history("standby", Record::Replicated)?, [item]);
        assert_eq!(sim.history("home", Record::Acknowledged)?, [item]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn recover_acknowledged_request() -> Result<(), Box<dyn std::error::Error>> {
    for spent in [false, true] {
        let mut sim =
            support::fleet(&[("standby", Role::Standby), ("witness", Role::Witness)]).await?;
        sim.act("home", Action::Record("request", "t"))?;
        sim.act("home", Action::Approve("t:deploy", "once"))?;
        if spent {
            sim.act("home", Action::Consume("t:deploy"))?;
        }
        sim.sync("standby").await?;
        assert_eq!(
            sim.history("home", Record::Acknowledged)?,
            ["request", "approval"]
        );
        sim.kill("home");
        sim.act("standby", Action::Promote)?;
        assert_eq!(sim.history("standby", Record::Requests)?, ["t"]);
        assert_eq!(
            sim.history("standby", Record::Grants("t:deploy"))?,
            ["once"]
        );
        assert_eq!(
            sim.history("standby", Record::Consumed)?,
            if spent { vec!["t:deploy"] } else { vec![] }
        );
        assert_eq!(
            sim.history("standby", Record::Prompts)?,
            Vec::<String>::new()
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn crash_before_effect() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker), ("service", Role::Worker)]).await?;
    sim.act("home", Action::Approve("pay", "once"))?;
    sim.act("worker", Action::CrashAt("before effect"))?;
    sim.act("worker", Action::Invoke("t", "pay"))?;
    sim.restart("worker");
    assert_eq!(sim.history("home", Record::Held)?, ["pay"]);
    assert_eq!(
        sim.history("service", Record::Effects)?,
        Vec::<String>::new()
    );
    sim.act("worker", Action::Reconcile("pay"))?;
    sim.act("worker", Action::Replay("pay"))?;
    assert_eq!(sim.history("service", Record::Effects)?, ["pay"]);
    assert_eq!(
        sim.history("home", Record::Journal("pay"))?,
        ["intent", "absent", "confirmed"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn lose_effect_reply() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("worker", Role::Worker),
        ("standby", Role::Standby),
        ("service", Role::Worker),
    ])
    .await?;
    sim.act("worker", Action::CrashAt("after effect"))?;
    sim.act("worker", Action::Invoke("t", "pay"))?;
    sim.restart("worker");
    sim.act("worker", Action::Replay("pay"))?;
    assert_eq!(sim.history("home", Record::Held)?, ["pay"]);
    assert_eq!(sim.history("service", Record::Effects)?, ["pay"]);
    sim.act("standby", Action::Reconcile("pay"))?;
    sim.act("worker", Action::Replay("pay"))?;
    assert_eq!(sim.history("service", Record::Effects)?, ["pay"]);
    assert_eq!(
        sim.history("home", Record::Journal("pay"))?,
        ["intent", "confirmed"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn keep_unknown_outcome() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("standby", Role::Standby),
        ("witness", Role::Witness),
        ("service", Role::Worker),
    ])
    .await?;
    sim.act("home", Action::CrashAt("after effect"))?;
    sim.act("home", Action::Invoke("t", "pay"))?;
    sim.partition("standby", "service");
    sim.act("standby", Action::Promote)?;
    sim.act("standby", Action::Reconcile("pay"))?;
    sim.act("standby", Action::Replay("pay"))?;
    sim.act("standby", Action::Require("next", "pay"))?;
    sim.act("standby", Action::Launch("next"))?;
    assert_eq!(sim.history("standby", Record::Held)?, ["pay"]);
    assert_eq!(sim.history("standby", Record::Queue)?, ["next"]);
    assert_eq!(sim.history("service", Record::Effects)?, ["pay"]);
    assert_eq!(
        sim.history("standby", Record::Recovery("pay"))?,
        ["unknown outcome"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn replay_confirmed_result() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("standby", Role::Standby),
        ("worker", Role::Worker),
        ("service", Role::Worker),
    ])
    .await?;
    sim.act("home", Action::CrashAt("after commit before receipt"))?;
    sim.act("home", Action::Invoke("t", "pay"))?;
    sim.act("standby", Action::Promote)?;
    sim.act("standby", Action::RaceCalls("pay", "worker", "standby"))?;
    assert_eq!(sim.history("service", Record::Effects)?, ["pay"]);
    assert_eq!(sim.history("worker", Record::Results)?, ["pay:confirmed"]);
    assert_eq!(sim.history("standby", Record::Results)?, ["pay:confirmed"]);
    assert_eq!(
        sim.history("standby", Record::Journal("pay"))?,
        ["intent", "confirmed"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reconcile_absence_after_partition() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker), ("service", Role::Worker)]).await?;
    sim.act("home", Action::Approve("pay", "once"))?;
    sim.partition("worker", "service");
    sim.act("worker", Action::Invoke("t", "pay"))?;
    sim.act("worker", Action::Reconcile("pay"))?;
    sim.act("worker", Action::Replay("pay"))?;
    assert_eq!(sim.history("home", Record::Held)?, ["pay"]);
    assert_eq!(sim.history("home", Record::Journal("pay"))?, ["intent"]);
    sim.heal("worker", "service");
    sim.act("worker", Action::Replay("pay"))?;
    assert_eq!(
        sim.history("service", Record::Effects)?,
        Vec::<String>::new()
    );
    sim.act("worker", Action::Reconcile("pay"))?;
    assert_eq!(
        sim.history("home", Record::Journal("pay"))?,
        ["intent", "absent"]
    );
    sim.act("worker", Action::Replay("pay"))?;
    sim.act("worker", Action::Replay("pay"))?;
    assert_eq!(sim.history("service", Record::Effects)?, ["pay"]);
    assert_eq!(
        sim.history("home", Record::Journal("pay"))?,
        ["intent", "absent", "confirmed"]
    );
    assert_eq!(sim.history("home", Record::Consumed)?, ["pay"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn revoke_between_absence_and_retry() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker), ("service", Role::Worker)]).await?;
    sim.act("home", Action::Approve("pay", "once"))?;
    sim.act("worker", Action::CrashAt("before effect"))?;
    sim.act("worker", Action::Invoke("t", "pay"))?;
    sim.restart("worker");
    sim.act("worker", Action::Reconcile("pay"))?;
    sim.act("home", Action::Revoke("pay"))?;
    sim.act("worker", Action::Replay("pay"))?;
    assert_eq!(
        sim.history("service", Record::Effects)?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("home", Record::Refusals)?, ["revoked"]);
    assert_eq!(
        sim.history("home", Record::Journal("pay"))?,
        ["intent", "absent"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N06-E32"]
async fn clear_unknown_after_confirmed_absence() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker), ("service", Role::Worker)]).await?;
    sim.act("worker", Action::CrashAt("before effect"))?;
    sim.act("worker", Action::Invoke("t", "pay"))?;
    sim.restart("worker");
    sim.partition("worker", "service");
    sim.act("worker", Action::Reconcile("pay"))?;
    assert_eq!(
        sim.history("home", Record::Recovery("pay"))?,
        ["unknown outcome"]
    );
    sim.heal("worker", "service");
    sim.act("worker", Action::Reconcile("pay"))?;
    assert_eq!(
        sim.history("home", Record::Journal("pay"))?,
        ["intent", "absent"]
    );
    assert_eq!(
        sim.history("service", Record::Effects)?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("home", Record::Recovery("pay"))?,
        Vec::<String>::new()
    );
    Ok(())
}
