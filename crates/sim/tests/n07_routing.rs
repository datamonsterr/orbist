mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
async fn pause_during_admission() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    sim.act("home", Action::Configure("worker", "Balanced"))?;
    sim.act("home", Action::Prepare("t"))?;
    sim.act("home", Action::Configure("worker", "Paused"))?;
    sim.act("worker", Action::Measure("cpu", "idle"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(sim.history("home", Record::Queue)?, ["t"]);
    assert_eq!(
        sim.history("worker", Record::Running)?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("home", Record::Applied("worker"))?, ["Paused"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reserve_build_and_agent() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    sim.act("home", Action::Limit("worker", "agents", "1"))?;
    sim.act("home", Action::Limit("worker", "builds", "1"))?;
    sim.act("home", Action::Limit("worker", "ram", "8"))?;
    sim.act("home", Action::Demand("build", "ram", "6"))?;
    sim.act("home", Action::Demand("agent", "ram", "2"))?;
    sim.act("home", Action::Batch("build1,build2,agent1,agent2"))?;
    assert_eq!(
        sim.history("worker", Record::Running)?,
        ["build1", "agent1"]
    );
    assert_eq!(sim.history("home", Record::Queue)?, ["build2", "agent2"]);
    assert_eq!(sim.history("worker", Record::Reserved("ram"))?, ["8"]);
    assert_eq!(sim.history("worker", Record::Peak("agents"))?, ["1"]);
    assert_eq!(sim.history("worker", Record::Peak("builds"))?, ["1"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn admit_small_server_work() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("small", Role::Worker), ("large", Role::Worker)]).await?;
    sim.act("home", Action::Limit("small", "ram", "4"))?;
    sim.act("home", Action::Limit("large", "ram", "16"))?;
    sim.act("home", Action::Demand("build", "ram", "8"))?;
    sim.act("home", Action::Demand("light", "ram", "1"))?;
    sim.act("home", Action::Batch("build,light"))?;
    assert_eq!(sim.history("small", Record::Running)?, ["light"]);
    assert_eq!(sim.history("large", Record::Running)?, ["build"]);
    assert_eq!(sim.history("small", Record::Reserved("ram"))?, ["1"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn prefer_powered_worker() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("laptop", Role::Worker), ("worker", Role::Worker)]).await?;
    sim.act("laptop", Action::Measure("power", "battery"))?;
    sim.act("laptop", Action::Measure("cpu", "busy"))?;
    sim.act("worker", Action::Measure("power", "plugged"))?;
    sim.act("home", Action::Configure("quality", "equal"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(sim.history("home", Record::Owner("t"))?, ["worker"]);
    assert_eq!(
        sim.history("laptop", Record::Running)?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn preserve_interactive_reserve() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Configure("reserve", "1"))?;
    sim.act("home", Action::Configure("urgent", "high priority"))?;
    sim.act("home", Action::Flood("urgent"))?;
    sim.act("home", Action::Launch("low"))?;
    sim.act("home", Action::Launch("interactive"))?;
    assert_eq!(
        sim.history("home", Record::Running)?,
        ["urgent", "interactive"]
    );
    for _ in 0..100 {
        if sim
            .history("home", Record::Launches)?
            .contains(&"low".to_owned())
        {
            break;
        }
        sim.act("home", Action::Finish("urgent"))?;
        sim.act("home", Action::Launch("urgent"))?;
        sim.advance(std::time::Duration::from_secs(5)).await;
    }
    assert!(
        sim.history("home", Record::Launches)?
            .contains(&"low".to_owned())
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn rebalance_without_alert() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Place("t", "left"))?;
    sim.act("left", Action::Measure("quota", "near reset shortfall"))?;
    sim.act("right", Action::Measure("quota", "sufficient"))?;
    sim.act("home", Action::Rebalance)?;
    assert_eq!(sim.history("home", Record::Owner("t"))?, ["right"]);
    assert_eq!(sim.history("home", Record::Prompts)?, Vec::<String>::new());
    assert_eq!(sim.history("home", Record::Attempts)?, ["t:1"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn keep_offered_work_in_place() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Place("t", "left"))?;
    sim.sync("left").await?;
    sim.act("left", Action::Measure("quota", "near reset shortfall"))?;
    sim.act("home", Action::Rebalance)?;
    assert_eq!(sim.history("home", Record::Owner("t"))?, ["left"]);
    assert_eq!(sim.executions("left") + sim.executions("right"), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn require_backlog_opt_in() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    sim.act("home", Action::Slots("worker", "2"))?;
    sim.act("home", Action::Configure("reserve", "1"))?;
    sim.act("home", Action::Flood("backlog"))?;
    assert_eq!(
        sim.history("worker", Record::Running)?,
        Vec::<String>::new()
    );
    sim.act("home", Action::Configure("backlog", "enabled"))?;
    sim.act("home", Action::Prepare("next"))?;
    sim.act("home", Action::Configure("backlog", "disabled"))?;
    sim.act("home", Action::Launch("next"))?;
    sim.act("home", Action::Launch("interactive"))?;
    assert_eq!(
        sim.history("worker", Record::Running)?,
        ["backlog1", "interactive"]
    );
    assert_eq!(sim.history("worker", Record::Peak("backlog"))?, ["1"]);
    assert_eq!(sim.history("home", Record::Queue)?, ["next"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn restore_reservations() -> Result<(), Box<dyn std::error::Error>> {
    for point in ["before admission", "after admission", "lost receipt"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Slots("worker", "1"))?;
        sim.act("home", Action::CrashAt(point))?;
        sim.act("home", Action::Launch("t"))?;
        sim.restart("home");
        sim.act("home", Action::Reconcile("t"))?;
        sim.act("home", Action::Replay("t"))?;
        sim.sync("worker").await?;
        assert_eq!(sim.executions("worker"), 1);
        assert_eq!(sim.history("worker", Record::Reserved("agents"))?, ["1"]);
        sim.act("worker", Action::Finish("t"))?;
        assert_eq!(sim.history("worker", Record::Reserved("agents"))?, ["0"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reject_untrusted_capacity() -> Result<(), Box<dyn std::error::Error>> {
    for fault in [
        "stale",
        "incompatible",
        "revoked",
        "wrong pin",
        "foreign tailnet",
    ] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.partition("home", "worker");
        sim.act("worker", Action::Measure("capacity", "canary"))?;
        sim.act("worker", Action::IdentityFault(fault))?;
        sim.heal("home", "worker");
        sim.act("worker", Action::Replay("capacity"))?;
        sim.act("home", Action::Launch("t"))?;
        assert_eq!(sim.history("home", Record::Queue)?, ["t"]);
        assert_eq!(sim.history("home", Record::Refusals)?, [fault]);
        assert_eq!(sim.history("home", Record::Launches)?, Vec::<String>::new());
        assert!(
            !sim.history("home", Record::Logs)?
                .join(" ")
                .contains("canary")
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn observe_actual_limits() -> Result<(), Box<dyn std::error::Error>> {
    for resource in ["ram", "cpu", "disk", "network", "gpu"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Limit("worker", resource, "100"))?;
        sim.act("home", Action::Demand("build", resource, "60"))?;
        sim.act("home", Action::Demand("agent", resource, "40"))?;
        sim.act("home", Action::Batch("build,agent"))?;
        sim.act("worker", Action::Measure(resource, "100"))?;
        sim.act("home", Action::Demand("next", resource, "1"))?;
        sim.act("home", Action::Launch("next"))?;
        assert_eq!(sim.history("worker", Record::Running)?, ["build", "agent"]);
        assert_eq!(sim.history("worker", Record::Reserved(resource))?, ["100"]);
        assert_eq!(sim.history("worker", Record::Peak(resource))?, ["100"]);
        assert_eq!(sim.history("home", Record::Queue)?, ["next"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn spend_within_budget() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    for account in ["alpha", "beta"] {
        sim.act("worker", Action::SignIn(account, "accept"))?;
        sim.act("home", Action::Quota(account, "now", "100"))?;
        sim.act("home", Action::Limit(account, "budget", "50"))?;
    }
    sim.act("home", Action::Spend("alpha", "earlier", "40"))?;
    for task in ["first", "second"] {
        sim.act("home", Action::Demand(task, "tokens", "20"))?;
    }
    sim.act("home", Action::Launch("first"))?;
    assert_eq!(sim.history("home", Record::Account("first"))?, ["beta"]);
    sim.act("home", Action::Spend("beta", "later", "40"))?;
    sim.act("home", Action::Launch("second"))?;
    assert_eq!(sim.history("home", Record::Queue)?, ["second"]);
    assert_eq!(sim.history("home", Record::Refusals)?, ["over budget"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn forecast_the_account_before_launch() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    for (account, left, resets, model) in [
        ("alpha", "10", "1", "small"),
        ("beta", "100", "9", "medium"),
        ("gamma", "100", "5", "large"),
    ] {
        sim.act("worker", Action::SignIn(account, "accept"))?;
        sim.act("home", Action::Quota(account, "now", left))?;
        sim.act("home", Action::Limit(account, "reset", resets))?;
        sim.act(
            "home",
            Action::Configure(&format!("model:{account}"), model),
        )?;
    }
    sim.act("home", Action::Demand("t", "tokens", "50"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(sim.history("home", Record::Account("t"))?, ["gamma"]);
    assert_eq!(sim.history("home", Record::Model("t"))?, ["large"]);
    sim.act("home", Action::Demand("big", "tokens", "500"))?;
    sim.act("home", Action::Launch("big"))?;
    assert_eq!(sim.history("home", Record::Queue)?, ["big"]);
    assert_eq!(sim.history("home", Record::Refusals)?, ["quota shortfall"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn presets_move_and_stop_work() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    for machine in ["left", "right"] {
        sim.act("home", Action::Limit(machine, "ram", "8"))?;
    }
    sim.act("home", Action::Configure("left", "Background"))?;
    sim.act("home", Action::Demand("t", "ram", "6"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(sim.history("home", Record::Owner("t"))?, ["right"]);
    for machine in ["left", "right"] {
        sim.act("home", Action::Configure(machine, "Paused"))?;
    }
    sim.act("home", Action::Launch("next"))?;
    assert_eq!(sim.history("home", Record::Queue)?, ["next"]);
    assert_eq!(sim.history("home", Record::Refusals)?, ["paused"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reuse_the_warm_machine() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("right", Action::Measure("session", "t"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(sim.history("home", Record::Owner("t"))?, ["right"]);
    assert_eq!(sim.history("home", Record::Reused("t"))?, ["true"]);
    assert_eq!(sim.history("home", Record::Judgments)?, ["0"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn judge_only_a_genuine_tie() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Configure("judge", "right"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(sim.history("home", Record::Owner("t"))?, ["right"]);
    assert_eq!(sim.history("home", Record::Judgments)?, ["1"]);
    sim.act("home", Action::Launch("u"))?;
    assert_eq!(sim.history("home", Record::Owner("u"))?, ["left"]);
    assert_eq!(sim.history("home", Record::Judgments)?, ["1"]);
    Ok(())
}
