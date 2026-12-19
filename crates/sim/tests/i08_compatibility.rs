#[path = "support/disk.rs"]
mod disk;
mod support;
use orbist_fleet::{Liveness, SessionError};
use orbist_protocol::{AttemptState, ProtocolVersion, Refusal, Role};
use orbist_sim::journey::{Action, Record};
use orbist_sim::{Sim, SimError, attempt};

#[tokio::test(start_paused = true)]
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
        ("newer", Role::Worker),
        ("worker", Role::Worker),
    ] {
        sim.add(peer, role, "team")?;
        let major = match peer {
            "worker" => 16,
            "newer" => 17,
            _ => 15,
        };
        sim.set_version(peer, ProtocolVersion { major, minor: 0 })?;
    }
    sim.pair("phone").await?;
    let legacy_error = sim.pair("legacy").await.unwrap_err();
    assert!(matches!(
        legacy_error,
        SimError::Session(SessionError::Refused {
            reason: Refusal::MajorOutOfWindow,
            detail: Some(_),
        })
    ));
    let legacy_text = legacy_error.to_string();
    assert!(legacy_text.contains("15"), "{legacy_text}");
    assert!(legacy_text.contains("16"), "{legacy_text}");
    assert!(legacy_text.contains("update the worker"), "{legacy_text}");
    let newer_error = sim.pair("newer").await.unwrap_err();
    assert!(matches!(
        newer_error,
        SimError::Session(SessionError::Refused {
            reason: Refusal::MajorOutOfWindow,
            detail: Some(_),
        })
    ));
    let newer_text = newer_error.to_string();
    assert!(newer_text.contains("17"), "{newer_text}");
    assert!(newer_text.contains("16"), "{newer_text}");
    assert!(
        newer_text.contains("update the coordinator"),
        "{newer_text}"
    );
    sim.pair("worker").await?;
    assert_eq!(sim.liveness("legacy"), None);
    assert_eq!(sim.liveness("newer"), None);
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
        Err(SimError::Session(SessionError::Refused {
            reason: Refusal::Revoked,
            ..
        }))
    ));
    assert!(matches!(
        sim.assign("worker", &work),
        Err(SimError::Refused(Refusal::Revoked))
    ));
    Ok(())
}

#[tokio::test(start_paused = true)]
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

#[tokio::test(start_paused = true)]
async fn upgrade_running_assignment_and_setting() -> Result<(), Box<dyn std::error::Error>> {
    use orbist_engine::execution;
    use orbist_fleet::Coordinator;
    use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
    use orbist_store::{CURRENT_SCHEMA, Migration, Scope, Store, StoreError};

    fn upgrade(mut rows: Vec<orbist_store::Record>) -> Result<Vec<orbist_store::Record>, String> {
        let setting = rows
            .iter_mut()
            .find(|row| row.scope == Scope::Engine && row.key == "setting/tool")
            .ok_or("missing setting")?;
        let version = setting.value["value"].as_str().ok_or("missing version")?;
        setting.value["value"] = format!("pinned:{version}").into();
        Ok(rows)
    }
    const NEXT: &[Migration] = &[upgrade];

    let disk = disk::Disk::new("i08-running-upgrade")?;
    let path = disk.store();
    let mut sim = Sim::new("home", "team");
    sim.reopen_home(&path)?;
    sim.add("worker", Role::Worker, "team")?;
    sim.pair("worker").await?;
    let work = attempt("build", "a");
    sim.assign("worker", &work)?;
    sim.sync("worker").await?;
    assert_eq!(sim.state(&work), Some(AttemptState::Running));
    drop(sim);

    let mut store = Store::open(&path)?;
    execution::edit_setting(&mut store, "tool", 0, "v2")?;
    drop(store);
    for _ in 0..2 {
        let store = Store::open_with(&path, NEXT)?;
        let setting = execution::setting(&store, "tool")?;
        assert_eq!(setting.value.as_deref(), Some("pinned:v2"));
        assert_eq!(setting.revision, 1);
        let identity = PeerIdentity {
            node_key: NodeKey("node-home".into()),
            tailnet_id: TailnetId("team".into()),
            device_name: "home".into(),
        };
        let mut home = Coordinator::restore(identity, "100.64.0.1:4100".parse()?, store)?;
        home.assign(&NodeKey("node-worker".into()), work.clone())?;
        assert_eq!(home.assignments().count(), 1);
        assert_eq!(
            home.assignment(&work).map(|assignment| &assignment.state),
            Some(&AttemptState::Running)
        );
        drop(home);
        assert!(matches!(
            Store::open(&path),
            Err(StoreError::Newer {
                found: 2,
                supported: CURRENT_SCHEMA
            })
        ));
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn block_dispatch_from_unrecoverable_home() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    for device in ["home", "worker"] {
        sim.act(device, Action::Installed("v1.9.0", "stable", "direct"))?;
    }
    sim.act("home", Action::OfferUpdate("v1.10.0", "stable"))?;
    sim.act(
        "home",
        Action::UpdateFault("backup missing after incompatible migration"),
    )?;
    sim.act("home", Action::UpdateFault("health check failed"))?;
    sim.act("home", Action::Updater("update now"))?;
    sim.kill("home");
    sim.restart("home");
    sim.act("home", Action::Updater("scheduled check"))?;
    assert_eq!(
        sim.history("home", Record::UpdateData)?,
        ["v1.10.0", "unopened"]
    );
    assert_eq!(
        sim.history("home", Record::UpdateStatus)?,
        ["manual recovery", "missing backup"]
    );
    for device in ["home", "worker"] {
        sim.act("home", Action::Start(device, device))?;
        assert_eq!(sim.history(device, Record::Running)?, Vec::<String>::new());
    }
    Ok(())
}
