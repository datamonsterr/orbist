mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
async fn legacy_bind_adapter_selection() -> Result<(), Box<dyn std::error::Error>> {
    check_selection(Action::Configure("adapter", "SO")).await
}

#[tokio::test(start_paused = true)]
async fn bind_native_selection() -> Result<(), Box<dyn std::error::Error>> {
    for driver in ["codex app-server", "claude", "agy acp"] {
        check_selection(Action::NativeRuntime(driver)).await?;
    }
    Ok(())
}

async fn check_selection(runtime: Action<'_>) -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("view", Role::Phone),
        ("left", Role::Worker),
        ("right", Role::Worker),
    ])
    .await?;
    sim.act("home", runtime)?;
    if let Action::NativeRuntime(driver) = runtime {
        sim.act("home", Action::Account("pro", "right"))?;
        sim.act("home", Action::Account("spare", "left"))?;
        sim.act("home", Action::Discover("left"))?;
        sim.act("home", Action::Discover("right"))?;
        assert_eq!(
            sim.history("home", Record::DiscoveredDrivers)?,
            [
                format!("left:{driver}:spare"),
                format!("right:{driver}:pro")
            ]
        );
    }
    sim.act("home", Action::Pin("t", "right", "pro", "large"))?;
    sim.act("view", Action::Approve("t", "once"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(
        sim.history("right", Record::Selection("t"))?,
        ["right", "pro", "large"]
    );
    if let Action::NativeRuntime(driver) = runtime {
        assert_eq!(sim.history("right", Record::ExternalProcesses)?, [driver]);
        assert_eq!(
            sim.history("home", Record::ExternalProcesses)?,
            [] as [String; 0]
        );
        assert_eq!(sim.executions("right"), 1);
    }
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
async fn legacy_reject_rerouting_race() -> Result<(), Box<dyn std::error::Error>> {
    check_rerouting_race(Action::Configure("adapter", "SO")).await
}

#[tokio::test(start_paused = true)]
async fn reject_rerouting_race() -> Result<(), Box<dyn std::error::Error>> {
    for driver in ["codex app-server", "claude", "agy acp"] {
        check_rerouting_race(Action::NativeRuntime(driver)).await?;
    }
    Ok(())
}

async fn check_rerouting_race(runtime: Action<'_>) -> Result<(), Box<dyn std::error::Error>> {
    for change in ["revoked", "capacity exhausted"] {
        let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
        sim.act("home", runtime)?;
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
async fn legacy_recover_adapter_receipt() -> Result<(), Box<dyn std::error::Error>> {
    check_receipt_recovery(Action::Configure("adapter", "SO")).await
}

#[tokio::test(start_paused = true)]
async fn recover_native_receipt() -> Result<(), Box<dyn std::error::Error>> {
    for driver in ["codex app-server", "claude", "agy acp"] {
        check_receipt_recovery(Action::NativeRuntime(driver)).await?;
    }
    Ok(())
}

async fn check_receipt_recovery(runtime: Action<'_>) -> Result<(), Box<dyn std::error::Error>> {
    for point in ["before order", "after launch"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", runtime)?;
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
async fn legacy_reject_incompatible_adapter() -> Result<(), Box<dyn std::error::Error>> {
    check_incompatible_worker(Action::Configure("adapter", "SO")).await
}

#[tokio::test(start_paused = true)]
async fn reject_incompatible_driver() -> Result<(), Box<dyn std::error::Error>> {
    for driver in ["codex app-server", "claude", "agy acp"] {
        check_incompatible_worker(Action::NativeRuntime(driver)).await?;
    }
    Ok(())
}

async fn check_incompatible_worker(runtime: Action<'_>) -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["no binding", "wrong pin", "foreign tailnet"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", runtime)?;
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

#[tokio::test(start_paused = true)]
async fn fence_login_epoch() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("old", Role::Worker),
        ("left", Role::Worker),
        ("right", Role::Worker),
    ])
    .await?;
    sim.act("home", Action::NativeRuntime("codex app-server"))?;
    sim.act("home", Action::LoginLease("pro", "old", 7))?;
    sim.act("home", Action::Pin("stale", "old", "pro", "large"))?;
    sim.act("home", Action::RaceLeaseTransfers("pro", "left", "right"))?;
    sim.partition("home", "old");
    sim.restart("home");
    sim.heal("home", "old");
    sim.sync("old").await?;
    let holder = sim.history("home", Record::LoginHolder("pro"))?;
    assert!(holder == ["left"] || holder == ["right"]);
    assert_eq!(sim.history("home", Record::LoginEpoch("pro"))?, ["8"]);
    sim.act("old", Action::UseLoginEpoch("pro", 7))?;
    sim.act("home", Action::Launch("stale"))?;
    assert_eq!(
        sim.executions("old") + sim.executions("left") + sim.executions("right"),
        0
    );
    assert_eq!(sim.history("old", Record::Disclosures)?, [] as [String; 0]);
    let winner = &holder[0];
    sim.act("home", Action::Pin("fresh", winner, "pro", "large"))?;
    sim.act(winner, Action::UseLoginEpoch("pro", 8))?;
    sim.act("home", Action::Launch("fresh"))?;
    assert_eq!(sim.executions(winner), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn switch_codex_session() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    sim.act("home", Action::NativeRuntime("codex app-server"))?;
    for (account, directory) in [
        ("personal", "home-a"),
        ("team", "home-b"),
        ("system", "host"),
    ] {
        sim.act("worker", Action::CodexHome(account, directory))?;
        sim.act("home", Action::Account(account, "worker"))?;
    }
    sim.act("home", Action::Pin("t", "worker", "personal", "large"))?;
    sim.act("home", Action::Launch("t"))?;
    sim.act("home", Action::Draft("t", "unsent"))?;
    let session = sim.history("worker", Record::Session("t"))?;
    assert_ne!(session, [] as [String; 0]);
    for (choice, identity) in [
        ("Pinned:team", "team"),
        ("system", "system"),
        ("Auto", "personal"),
    ] {
        if choice == "Auto" {
            for account in ["team", "system"] {
                sim.act("home", Action::Restrict(account, "disabled"))?;
            }
        }
        sim.act("home", Action::SwitchLogin("t", "cli", choice))?;
        assert_eq!(sim.history("home", Record::Draft("t"))?, ["unsent"]);
        sim.act("home", Action::Turn("t", choice))?;
        assert_eq!(sim.history("worker", Record::Session("t"))?, session);
        assert_eq!(
            sim.history("worker", Record::Selection("t"))?,
            ["worker", identity, "large"]
        );
        assert_eq!(sim.history("home", Record::Disclosures)?, [] as [String; 0]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn steer_native_antigravity() -> Result<(), Box<dyn std::error::Error>> {
    for concurrent in [true, false] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::NativeRuntime("agy acp"))?;
        sim.act("home", Action::Account("pro", "worker"))?;
        sim.act("home", Action::Pin("t", "worker", "pro", "gemini"))?;
        sim.act("home", Action::Launch("t"))?;
        sim.act("home", Action::Turn("t", "build"))?;
        if !concurrent {
            sim.act("worker", Action::Fault("concurrent prompt unsupported"))?;
        }
        sim.act("home", Action::Fault("lose steering acknowledgement"))?;
        sim.act("home", Action::Steer("t", "test first"))?;
        sim.act("home", Action::Replay("t"))?;
        let mut calls = vec!["session/prompt:build"];
        if !concurrent {
            calls.push("session/cancel");
        }
        calls.push("session/prompt:test first");
        assert_eq!(sim.history("worker", Record::DriverCalls("t"))?, calls);
        assert_eq!(
            sim.history("home", Record::Conversation("t"))?,
            ["build", "test first"]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn refuse_repin_under_old_approval() -> Result<(), Box<dyn std::error::Error>> {
    for driver in ["codex app-server", "claude", "agy acp"] {
        let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
        sim.act("home", Action::NativeRuntime(driver))?;
        for account in ["original", "replacement"] {
            sim.act("home", Action::Account(account, "worker"))?;
        }
        sim.act("home", Action::Pin("t", "worker", "original", "large"))?;
        sim.act("view", Action::Approve("t", "once"))?;
        sim.kill("home");
        sim.restart("home");
        sim.act("home", Action::Pin("t", "worker", "replacement", "large"))?;
        sim.act("home", Action::Launch("t"))?;
        assert_eq!(sim.executions("worker"), 0);
        assert_eq!(
            sim.history("worker", Record::ExternalProcesses)?,
            Vec::<String>::new()
        );
        assert_eq!(sim.history("home", Record::Consumed)?, Vec::<String>::new());
        assert_eq!(sim.history("home", Record::Prompts)?, ["t"]);
        sim.act("view", Action::Approve("t", "once"))?;
        sim.act("home", Action::Launch("t"))?;
        assert_eq!(sim.executions("worker"), 1);
        assert_eq!(sim.history("home", Record::Consumed)?, ["t"]);
        assert_eq!(
            sim.history("worker", Record::Selection("t"))?,
            ["worker", "replacement", "large"]
        );
    }
    Ok(())
}
