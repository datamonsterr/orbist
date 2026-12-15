mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
async fn reject_remote_debug() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["unsupported", "revoked"] {
        let mut sim = support::fleet(&[("view", Role::Phone)]).await?;
        sim.act("home", Action::Restrict("view", fault))?;
        for operation in ["observe live", "observe detail", "sql"] {
            sim.act("view", Action::Invoke("debug", operation))?;
            assert_eq!(
                sim.history("view", Record::Disclosures)?,
                Vec::<String>::new()
            );
        }
        assert_eq!(
            sim.history("home", Record::Refusals)?,
            [fault, fault, fault]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn revoke_diagnostic_share() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("sink", Role::Worker)]).await?;
    sim.act("view", Action::Approve("diagnostics", "once"))?;
    sim.partition("home", "sink");
    sim.act("home", Action::Invoke("diagnostics", "upload"))?;
    sim.act("view", Action::Revoke("diagnostics"))?;
    sim.heal("home", "sink");
    sim.act("home", Action::Replay("diagnostics"))?;
    assert_eq!(sim.history("sink", Record::Effects)?, Vec::<String>::new());
    sim.act("view", Action::Approve("diagnostics", "once"))?;
    sim.act("home", Action::Invoke("diagnostics", "upload"))?;
    sim.act("home", Action::Replay("diagnostics"))?;
    assert_eq!(sim.history("sink", Record::Effects)?, ["diagnostics"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn isolate_debug_streams() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["wrong pin", "foreign tailnet"] {
        let mut sim = support::fleet(&[("view", Role::Phone)]).await?;
        sim.act("view", Action::Attach("dev session"))?;
        sim.partition("home", "view");
        sim.act("view", Action::IdentityFault(fault))?;
        sim.heal("home", "view");
        sim.act("view", Action::Attach("dev session"))?;
        sim.act("view", Action::Invoke("debug", "provenance"))?;
        sim.act("view", Action::Invoke("debug", "diagnostics"))?;
        assert_eq!(
            sim.history("view", Record::Disclosures)?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("home", Record::Refusals)?,
            [fault, fault, fault]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn deny_corpus_scope_reuse() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("sink", Role::Worker)]).await?;
    sim.act("view", Action::Approve("diagnostics:vendor", "once"))?;
    sim.act("view", Action::Invoke("diagnostics:sink", "upload"))?;
    assert_eq!(sim.history("sink", Record::Effects)?, Vec::<String>::new());
    assert_eq!(sim.history("home", Record::Prompts)?, ["diagnostics:sink"]);
    assert_eq!(sim.history("home", Record::Consumed)?, Vec::<String>::new());
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I09-E14"]
async fn revoked_phone_cannot_flush_queued_export() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("phone", Role::Phone), ("sink", Role::Worker)]).await?;
    sim.act("phone", Action::Approve("diagnostics", "once"))?;
    sim.partition("home", "sink");
    sim.act("phone", Action::Invoke("diagnostics", "upload"))?;
    assert_eq!(sim.history("sink", Record::Effects)?, Vec::<String>::new());
    sim.remove("phone")?;
    sim.kill("home");
    sim.restart("home");
    sim.heal("home", "sink");
    sim.act("phone", Action::Replay("diagnostics"))?;
    assert_eq!(sim.history("sink", Record::Effects)?, Vec::<String>::new());
    assert_eq!(sim.history("home", Record::Refusals)?, ["revoked"]);
    Ok(())
}
