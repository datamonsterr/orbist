#[path = "support/disk.rs"]
mod disk;
mod support;
use orbist_fleet::{Liveness, SessionError};
use orbist_protocol::{AttemptState, ProtocolVersion, Refusal, Role};
use orbist_sim::journey::{Action, Record};
use orbist_sim::{Sim, SimError, attempt};

#[tokio::test(start_paused = true)]
#[ignore = "pending I08-E07"]
async fn recover_retention_reset() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("left", Action::Edit("kept", "a"))?;
    sim.act("right", Action::Edit("kept", "b"))?;
    sim.partition("home", "right");
    sim.act("home", Action::ConfirmReset("left:kept+right:kept"))?;
    sim.kill("home");
    sim.restart("home");
    sim.act("home", Action::Replay("reset"))?;
    assert_eq!(sim.history("left", Record::Effects)?, ["remove:kept"]);
    assert_eq!(sim.history("home", Record::Held)?, ["right:kept"]);
    assert_eq!(sim.history("right", Record::File("kept"))?, ["b"]);
    sim.heal("home", "right");
    sim.act("home", Action::Replay("reset"))?;
    assert_eq!(sim.history("right", Record::Effects)?, ["remove:kept"]);
    assert_eq!(sim.history("left", Record::Effects)?, ["remove:kept"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn compare_major_windows() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = Sim::new("home", "team");
    for (peer, role) in [
        ("phone", Role::Phone),
        ("legacy", Role::Worker),
        ("worker", Role::Worker),
    ] {
        sim.add(peer, role, "team")?;
        sim.set_version(
            peer,
            ProtocolVersion {
                major: if peer == "worker" { 16 } else { 15 },
                minor: 0,
            },
        )?;
    }
    sim.pair("phone").await?;
    assert!(matches!(
        sim.pair("legacy").await,
        Err(SimError::Session(SessionError::Refused(
            Refusal::MajorOutOfWindow
        )))
    ));
    sim.pair("worker").await?;
    assert_eq!(sim.liveness("legacy"), None);
    assert_eq!(sim.liveness("phone"), Some(Liveness::Online));
    sim.assign("worker", &attempt("t", "1"))?;
    sim.sync("worker").await?;
    assert_eq!(sim.executions("worker"), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn replay_order_after_restart() -> Result<(), Box<dyn std::error::Error>> {
    let disk = disk::Disk::new("i08-replay")?;
    let mut sim = Sim::new("home", "team");
    sim.reopen_home(&disk.store())?;
    sim.add("worker", Role::Worker, "team")?;
    sim.pair("worker").await?;
    let work = attempt("t", "a");
    sim.assign("worker", &work)?;
    sim.sync("worker").await?;
    sim.partition("home", "worker");
    sim.complete("worker", &work, "saved")?;
    sim.kill("home");
    sim.reopen_home(&disk.store())?;
    assert_eq!(sim.state(&work), Some(AttemptState::Running));
    sim.restart("home");
    sim.heal("home", "worker");
    sim.assign("worker", &work)?;
    sim.sync("worker").await?;
    sim.sync("worker").await?;
    assert_eq!(
        sim.state(&work),
        Some(AttemptState::Completed {
            output: "saved".into()
        })
    );
    assert_eq!(sim.executions("worker"), 1);
    sim.remove("worker")?;
    sim.reopen_home(&disk.store())?;
    assert!(matches!(
        sim.sync("worker").await,
        Err(SimError::Session(SessionError::Refused(Refusal::Revoked)))
    ));
    assert!(matches!(
        sim.assign("worker", &work),
        Err(SimError::Refused(Refusal::Revoked))
    ));
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I08-E20"]
async fn reject_cross_tailnet_upgrade() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["wrong pin", "foreign tailnet"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::IdentityFault(fault))?;
        sim.act("home", Action::Update("worker", "signed"))?;
        assert_eq!(sim.history("worker", Record::Refusals)?, [fault]);
        assert_eq!(
            sim.history("worker", Record::Effects)?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("worker", Record::Disclosures)?,
            Vec::<String>::new()
        );
    }
    Ok(())
}
