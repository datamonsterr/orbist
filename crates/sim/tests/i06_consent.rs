mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
#[ignore = "pending I06-E01"]
async fn gate_every_adapter() -> Result<(), Box<dyn std::error::Error>> {
    for adapter in [
        "shell",
        "local MCP",
        "browser sign-in",
        "secret",
        "builtin integration",
        "external integration",
    ] {
        for host in ["home", "worker"] {
            let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
            sim.act("home", Action::Grant("t", adapter))?;
            sim.act(host, Action::Invoke("t", adapter))?;
            assert_eq!(sim.history("home", Record::Effects)?, [adapter]);
            sim.act("home", Action::Revoke("t"))?;
            sim.act(host, Action::Invoke("t", adapter))?;
            assert_eq!(sim.history("home", Record::Refusals)?, ["revoked"]);
            assert_eq!(sim.history("home", Record::Effects)?, [adapter]);
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I06-E04"]
async fn consume_once_concurrently() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Approve("export", "once"))?;
    sim.act("home", Action::RaceCalls("export", "left", "right"))?;
    sim.act("left", Action::Replay("export"))?;
    sim.act("right", Action::Replay("export"))?;
    assert_eq!(sim.history("home", Record::Consumed)?, ["export"]);
    assert_eq!(sim.history("home", Record::Effects)?, ["export"]);
    assert_eq!(
        sim.history("home", Record::Refusals)?,
        ["spent", "spent", "spent"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I06-E07"]
async fn revoke_before_launch() -> Result<(), Box<dyn std::error::Error>> {
    for change in ["revoked", "expired", "unverifiable"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Approve("deploy", "once"))?;
        sim.partition("home", "worker");
        sim.act("home", Action::Restrict("deploy", change))?;
        sim.act("worker", Action::Invoke("t", "deploy"))?;
        sim.heal("home", "worker");
        sim.act("worker", Action::Replay("deploy"))?;
        assert_eq!(sim.history("home", Record::Effects)?, Vec::<String>::new());
        assert_eq!(sim.history("home", Record::Queue)?, ["deploy"]);
        assert_eq!(sim.history("home", Record::Refusals)?, [change]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I06-E08"]
async fn recover_consent_commit() -> Result<(), Box<dyn std::error::Error>> {
    for point in ["before approval", "after consumption", "after effect"] {
        let mut sim =
            support::fleet(&[("standby", Role::Standby), ("worker", Role::Worker)]).await?;
        sim.act("home", Action::CrashAt(point))?;
        sim.act("home", Action::Approve("publish", "once"))?;
        sim.act("worker", Action::Invoke("t", "publish"))?;
        sim.act("standby", Action::Promote)?;
        sim.act("worker", Action::Replay("publish"))?;
        if point == "before approval" {
            assert_eq!(
                sim.history("standby", Record::Grants("publish"))?,
                Vec::<String>::new()
            );
            assert_eq!(
                sim.history("worker", Record::Effects)?,
                Vec::<String>::new()
            );
        } else {
            assert_eq!(sim.history("standby", Record::Consumed)?, ["publish"]);
            if point == "after effect" {
                assert_eq!(sim.history("standby", Record::Held)?, ["publish"]);
                sim.act("standby", Action::Reconcile("publish"))?;
                assert_eq!(sim.history("worker", Record::Effects)?, ["publish"]);
            } else {
                assert_eq!(
                    sim.history("worker", Record::Effects)?,
                    Vec::<String>::new()
                );
            }
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I06-E10"]
async fn deny_foreign_secret() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["unsupported gate", "wrong pin", "foreign tailnet"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Grant("t", "secret"))?;
        sim.act("worker", Action::IdentityFault(fault))?;
        sim.act("worker", Action::Invoke("t", "secret"))?;
        assert_eq!(sim.history("home", Record::Refusals)?, [fault]);
        assert_eq!(
            sim.history("worker", Record::Disclosures)?,
            Vec::<String>::new()
        );
        assert_eq!(sim.history("home", Record::Effects)?, Vec::<String>::new());
    }
    Ok(())
}
