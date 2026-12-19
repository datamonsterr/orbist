mod support;
use orbist_fleet::SessionError;
use orbist_protocol::{Refusal, Role};
use orbist_sim::SimError;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
async fn compare_offline_edits() -> Result<(), Box<dyn std::error::Error>> {
    for setting in ["tool", "MCP", "skill", "environment"] {
        let mut sim = support::fleet(&[
            ("view", Role::Phone),
            ("tablet", Role::Phone),
            ("worker", Role::Worker),
        ])
        .await?;
        sim.act("home", Action::Configure(setting, "v1"))?;
        sim.sync("worker").await?;
        sim.partition("home", "worker");
        sim.act("view", Action::Configure(setting, "v2"))?;
        sim.act("tablet", Action::Configure(setting, "v3"))?;
        assert_eq!(sim.history("home", Record::Applied(setting))?, ["v1"]);
        assert_eq!(
            sim.history("view", Record::Conflict(setting))?,
            ["v2", "v3"]
        );
        assert_eq!(sim.history("worker", Record::Applied(setting))?, ["v1"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn converge_resolved_revision() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("view", Role::Phone),
        ("tablet", Role::Phone),
        ("worker", Role::Worker),
    ])
    .await?;
    sim.act("home", Action::Configure("tool", "v1"))?;
    sim.sync("worker").await?;
    sim.partition("home", "worker");
    sim.act("view", Action::Configure("tool", "v2"))?;
    sim.act("tablet", Action::Configure("tool", "v3"))?;
    sim.act("view", Action::Resolve("tool", "v3"))?;
    sim.heal("home", "worker");
    sim.sync("worker").await?;
    sim.act("worker", Action::Replay("receipt:v1"))?;
    assert_eq!(sim.history("home", Record::Applied("tool"))?, ["v3"]);
    assert_eq!(sim.history("worker", Record::Applied("tool"))?, ["v3"]);
    assert_eq!(
        sim.history("view", Record::Conflict("tool"))?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn wait_for_required_revision() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    sim.partition("home", "worker");
    sim.act("home", Action::Configure("tool", "v2"))?;
    sim.act("home", Action::Require("a", "tool:v2"))?;
    sim.act("home", Action::Batch("a,b"))?;
    sim.heal("home", "worker");
    sim.act("worker", Action::Fault("delay apply"))?;
    sim.sync("worker").await?;
    assert_eq!(sim.history("home", Record::Queue)?, ["a"]);
    assert_eq!(sim.history("worker", Record::Running)?, ["b"]);
    sim.act("worker", Action::Apply("v2"))?;
    assert_eq!(sim.history("worker", Record::Running)?, ["b", "a"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reject_incompatible_settings() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("left", Action::Fault("unsupported tool"))?;
    sim.act("home", Action::Configure("tool", "v2"))?;
    sim.act("home", Action::Require("t", "tool:v2"))?;
    sim.act("home", Action::Place("t", "left"))?;
    assert_eq!(sim.history("home", Record::Queue)?, ["t"]);
    assert_eq!(sim.history("home", Record::Refusals)?, ["unsupported tool"]);
    assert_eq!(sim.history("left", Record::Running)?, Vec::<String>::new());
    assert_eq!(sim.history("home", Record::Pending)?, ["tool:v2"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn prefer_existing_sign_in() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("right", Action::SignIn("pro", "accept"))?;
    sim.act("home", Action::Require("t", "account:pro"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(sim.history("home", Record::Owner("t"))?, ["right"]);
    assert_eq!(
        sim.history("left", Record::Disclosures)?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("home", Record::Disclosures)?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn distinguish_portability() -> Result<(), Box<dyn std::error::Error>> {
    for kind in ["portable", "bound"] {
        let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
        sim.act("left", Action::SignIn("pro", "accept"))?;
        sim.act("home", Action::Configure("pro", kind))?;
        sim.act("home", Action::Grant("right", "t:pro"))?;
        sim.act("home", Action::Require("t", "account:pro"))?;
        sim.act("home", Action::Place("t", "right"))?;
        if kind == "portable" {
            assert_eq!(sim.history("right", Record::Running)?, ["t"]);
            assert_eq!(sim.history("right", Record::Grants("t"))?, ["pro"]);
        } else {
            assert_eq!(sim.history("right", Record::Running)?, Vec::<String>::new());
            assert_eq!(sim.history("home", Record::Refusals)?, ["device bound"]);
            assert_eq!(
                sim.history("right", Record::Disclosures)?,
                Vec::<String>::new()
            );
            sim.act("home", Action::Place("t", "left"))?;
            assert_eq!(sim.history("left", Record::Running)?, ["t"]);
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn withhold_machine_grant() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Require("t", "secret"))?;
    sim.act("home", Action::Grant("right", "secret"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(sim.history("home", Record::Owner("t"))?, ["right"]);
    sim.act("home", Action::Revoke("right"))?;
    sim.act("home", Action::Require("b", "secret"))?;
    sim.act("home", Action::Launch("b"))?;
    assert_eq!(sim.history("home", Record::Queue)?, ["b"]);
    assert_eq!(sim.history("home", Record::Refusals)?, ["missing grant"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn revoke_offline_device() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    sim.act("home", Action::Grant("worker", "env"))?;
    sim.partition("home", "worker");
    sim.remove("worker")?;
    sim.heal("home", "worker");
    assert!(matches!(
        sim.sync("worker").await,
        Err(SimError::Session(SessionError::Refused {
            reason: Refusal::Revoked,
            ..
        }))
    ));
    sim.act("worker", Action::Replay("env"))?;
    assert_eq!(
        sim.history("worker", Record::Disclosures)?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("home", Record::Effects)?, Vec::<String>::new());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn limit_profile_payload() -> Result<(), Box<dyn std::error::Error>> {
    for profile in ["Personal", "Worker", "Restricted"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Configure("worker", profile))?;
        sim.act("home", Action::Grant("personal", "editor"))?;
        sim.act("home", Action::Grant("t", "repo"))?;
        sim.act("home", Action::Grant("worker", "read"))?;
        sim.act("worker", Action::Invoke("t", "inspect"))?;
        let fields = sim.history("worker", Record::Disclosures)?;
        match profile {
            "Personal" => assert_eq!(fields, ["editor", "repo", "read"]),
            "Worker" => assert_eq!(fields, ["repo", "read"]),
            _ => assert_eq!(fields, ["read"]),
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn prevent_assignment_reuse() -> Result<(), Box<dyn std::error::Error>> {
    for reason in ["different task", "wrong pin", "foreign tailnet"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Grant("t", "secret+env"))?;
        sim.act("home", Action::Configure("env", "canary"))?;
        let task = if reason == "different task" {
            "other"
        } else {
            sim.act("worker", Action::IdentityFault(reason))?;
            "t"
        };
        sim.act("worker", Action::Invoke(task, "secret+env"))?;
        assert_eq!(
            sim.history("worker", Record::Disclosures)?,
            Vec::<String>::new()
        );
        assert_eq!(sim.history("home", Record::Refusals)?, [reason]);
        assert_eq!(
            sim.history("worker", Record::Grants("other"))?,
            Vec::<String>::new()
        );
        assert!(
            !sim.history("home", Record::Logs)?
                .join(" ")
                .contains("canary")
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn hold_unapproved_change() -> Result<(), Box<dyn std::error::Error>> {
    for reason in ["withheld", "denied", "timeout", "unavailable"] {
        let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
        sim.act("view", Action::Restrict("install", reason))?;
        sim.act("worker", Action::Invoke("t", "install"))?;
        assert_eq!(
            sim.history("worker", Record::Effects)?,
            Vec::<String>::new()
        );
        assert_eq!(sim.history("home", Record::Queue)?, ["t"]);
        assert_eq!(sim.history("home", Record::Recovery("t"))?, [reason]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn invalidate_grant_before_effect() -> Result<(), Box<dyn std::error::Error>> {
    for change in ["policy", "input", "target"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Approve("transfer", "once"))?;
        sim.act("worker", Action::Mutate("transfer", change))?;
        sim.act("worker", Action::Invoke("t", "transfer"))?;
        assert_eq!(
            sim.history("worker", Record::Effects)?,
            Vec::<String>::new()
        );
        assert_eq!(sim.history("home", Record::Prompts)?, ["transfer"]);
        assert_eq!(sim.history("home", Record::Consumed)?, Vec::<String>::new());
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn recover_system_effect() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    sim.act("home", Action::Approve("install", "once"))?;
    sim.act("worker", Action::CrashAt("after install"))?;
    sim.act("worker", Action::Invoke("t", "install"))?;
    sim.restart("worker");
    sim.act("worker", Action::Reconcile("install"))?;
    sim.act("worker", Action::Replay("install"))?;
    assert_eq!(sim.history("worker", Record::Version)?, ["v2"]);
    assert_eq!(sim.history("worker", Record::Effects)?, ["install"]);
    assert_eq!(sim.history("home", Record::Consumed)?, ["install"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn isolate_conflicted_setting_on_reconnect() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("phone", Role::Phone), ("worker", Role::Worker)]).await?;
    sim.act("home", Action::Configure("tool", "v1"))?;
    sim.sync("worker").await?;
    sim.partition("home", "worker");
    sim.act("home", Action::Configure("tool", "v2"))?;
    sim.act("phone", Action::Configure("tool", "v3"))?;
    sim.act("home", Action::Configure("skill", "audit"))?;
    sim.kill("home");
    sim.restart("home");
    sim.heal("home", "worker");
    sim.sync("worker").await?;
    assert_eq!(sim.history("worker", Record::Applied("skill"))?, ["audit"]);
    assert_eq!(sim.history("worker", Record::Applied("tool"))?, ["v1"]);
    assert_eq!(
        sim.history("phone", Record::Conflict("tool"))?,
        ["v2", "v3"]
    );
    sim.act("phone", Action::Resolve("tool", "v2"))?;
    sim.sync("worker").await?;
    assert_eq!(sim.history("worker", Record::Applied("tool"))?, ["v2"]);
    assert_eq!(sim.history("home", Record::Pending)?, Vec::<String>::new());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn fence_revoked_apply() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    sim.act("home", Action::Configure("tool", "v1"))?;
    sim.sync("worker").await?;
    sim.act("worker", Action::Fault("delay apply"))?;
    sim.act("home", Action::Configure("tool", "v2"))?;
    sim.sync("worker").await?;
    assert_eq!(sim.history("home", Record::Pending)?, ["tool:v2"]);
    sim.remove("worker")?;
    sim.act("worker", Action::Apply("v2"))?;
    assert_eq!(sim.history("home", Record::Applied("tool"))?, ["v1"]);
    assert_eq!(sim.history("home", Record::Pending)?, ["tool:v2"]);
    Ok(())
}
