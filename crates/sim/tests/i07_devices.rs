mod support;
use orbist_fleet::{Liveness, SessionError};
use orbist_protocol::{Progress, ProgressStep, ProtocolVersion, Refusal, Role};
use orbist_sim::journey::{Action, Backend, Record};
use orbist_sim::{Sim, SimError, attempt};

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E01"]
async fn connect_helper_views() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
    sim.act("home", Action::Start("t", "worker"))?;
    for entry in ["window", "cli", "helper", "remote view"] {
        sim.act("view", Action::Attach(entry))?;
        assert_eq!(sim.history("view", Record::Running)?, ["t"]);
        assert_eq!(sim.history("home", Record::Writers)?, ["home"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E02"]
async fn exercise_native_phones() -> Result<(), Box<dyn std::error::Error>> {
    for platform in ["iOS", "Android"] {
        let mut sim = support::fleet(&[("phone", Role::Phone), ("worker", Role::Worker)]).await?;
        sim.act("phone", Action::Attach(platform))?;
        sim.act("home", Action::Start("t", "worker"))?;
        sim.act("worker", Action::Block("t", "confirm"))?;
        sim.sync("phone").await?;
        assert_eq!(sim.history("phone", Record::Blocked("t"))?, ["confirm"]);
        sim.act("phone", Action::Reply("t", "confirm"))?;
        sim.kill("phone");
        sim.restart("phone");
        sim.sync("phone").await?;
        assert_eq!(sim.history("worker", Record::Resumes("t"))?, ["confirm"]);
        assert_eq!(
            sim.history("phone", Record::Completed)?,
            Vec::<String>::new()
        );
        assert!(matches!(
            sim.assign("phone", &attempt("t", "2")),
            Err(SimError::Refused(Refusal::OutOfScope))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn both_tailnet_paths() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("ORBIST_TAILNET").as_deref() != Ok("1") {
        return Ok(());
    }
    for backend in [Backend::System, Backend::BuiltIn] {
        let mut sim = Sim::live(backend)?;
        for name in ["phone", "worker"] {
            sim.pair(name).await?;
            sim.sync(name).await?;
            assert_eq!(sim.liveness(name), Some(Liveness::Online));
        }
        assert!(matches!(
            sim.pair("foreign").await,
            Err(SimError::Session(SessionError::Refused(
                Refusal::ForeignTailnet
            )))
        ));
        assert_eq!(sim.liveness("foreign"), None);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E06"]
async fn change_worker_role() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
    sim.change_role("worker", Role::Phone)?;
    sim.sync("worker").await?;
    assert!(matches!(
        sim.assign("worker", &attempt("t", "1")),
        Err(SimError::Refused(Refusal::OutOfScope))
    ));
    sim.change_role("worker", Role::Worker)?;
    sim.sync("worker").await?;
    sim.act("worker", Action::SignIn("pro", "cancel"))?;
    assert_eq!(
        sim.history("worker", Record::Accounts)?,
        Vec::<String>::new()
    );
    sim.act("worker", Action::SignIn("pro", "accept"))?;
    assert_eq!(sim.history("worker", Record::Accounts)?, ["pro"]);
    assert_eq!(
        sim.history("view", Record::Disclosures)?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("home", Record::Disclosures)?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn remove_then_rejoin() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = Sim::new("home", "team");
    sim.add("phone", Role::Phone, "team")?;
    let old = sim.offer("phone", Role::Phone)?;
    sim.enroll("phone", &old).await?;
    sim.partition("home", "phone");
    sim.remove("phone")?;
    sim.heal("home", "phone");
    assert!(matches!(
        sim.sync("phone").await,
        Err(SimError::Session(SessionError::Refused(Refusal::Revoked)))
    ));
    assert!(matches!(
        sim.enroll("phone", &old).await,
        Err(SimError::Session(SessionError::Refused(
            Refusal::CredentialReused
        )))
    ));
    sim.pair("phone").await?;
    assert_eq!(sim.role("phone"), Some(Role::Phone));
    assert_eq!(sim.liveness("phone"), Some(Liveness::Online));
    assert!(matches!(
        sim.assign("phone", &attempt("t", "a")),
        Err(SimError::Refused(Refusal::OutOfScope))
    ));
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E08"]
async fn move_live_task() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Start("t", "left"))?;
    sim.act("left", Action::Edit("src", "unsaved"))?;
    sim.act("left", Action::Block("t", "q"))?;
    sim.partition("home", "left");
    sim.act("home", Action::MoveTask("t", "right"))?;
    sim.heal("home", "left");
    sim.sync("right").await?;
    assert_eq!(sim.history("home", Record::Owner("t"))?, ["right"]);
    assert_eq!(sim.history("right", Record::File("src"))?, ["unsaved"]);
    assert_eq!(sim.history("right", Record::Blocked("t"))?, ["q"]);
    assert_eq!(sim.history("left", Record::Running)?, Vec::<String>::new());
    assert_eq!(sim.history("home", Record::Tasks("global"))?, ["t"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E09"]
async fn reopen_each_move_step() -> Result<(), Box<dyn std::error::Error>> {
    for step in ["tasks", "projects", "list", "live", "final", "startup"] {
        let mut sim = support::fleet(&[("standby", Role::Standby), ("view", Role::Phone)]).await?;
        sim.act("home", Action::MoveHome("standby"))?;
        sim.act("home", Action::AdvanceMove(step))?;
        sim.kill("view");
        sim.kill("standby");
        sim.restart("standby");
        sim.restart("view");
        sim.sync("view").await?;
        sim.act("home", Action::Replay("previous progress"))?;
        assert_eq!(sim.history("view", Record::MoveStage)?, [step]);
        assert_eq!(
            sim.history("view", Record::ReceiverProgress)?,
            sim.history("standby", Record::ReceiverProgress)?
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn fallback_move_progress() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = Sim::new("home", "team");
    sim.add("phone", Role::Phone, "team")?;
    sim.set_version(
        "phone",
        ProtocolVersion {
            major: 15,
            minor: 0,
        },
    )?;
    sim.pair("phone").await?;
    sim.add("worker", Role::Worker, "team")?;
    sim.pair("worker").await?;
    let task = attempt("move", "1");
    sim.assign("worker", &task)?;
    let report = Progress {
        stage: "startup".into(),
        text: "Checking files".into(),
        steps: Some(vec![ProgressStep {
            name: "checking".into(),
            done: false,
        }]),
    };
    sim.record_progress(&task, report.clone())?;
    sim.watch("phone", &task)?;
    sim.sync("phone").await?;
    assert_eq!(
        sim.progress("phone"),
        Some(Progress {
            steps: None,
            ..report
        })
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E11"]
async fn reject_partial_move() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["rejected", "cancelled", "peer lost", "disk full"] {
        let mut sim = support::fleet(&[("standby", Role::Standby)]).await?;
        sim.act("home", Action::Edit("original", "intact"))?;
        sim.act("standby", Action::Fault(fault))?;
        sim.act("home", Action::MoveHome("standby"))?;
        assert_eq!(sim.history("home", Record::Writers)?, ["home"]);
        assert_eq!(sim.history("home", Record::File("original"))?, ["intact"]);
        assert_eq!(
            sim.history("standby", Record::Writers)?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("home", Record::Recovery("move"))?,
            [fault, "retry"]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E12"]
async fn crash_move_cutover() -> Result<(), Box<dyn std::error::Error>> {
    for side in ["home", "standby"] {
        for point in ["before transfer", "after fence", "after activation"] {
            let mut sim = support::fleet(&[("standby", Role::Standby)]).await?;
            sim.act(side, Action::CrashAt(point))?;
            sim.act("home", Action::MoveHome("standby"))?;
            sim.restart(side);
            sim.act("home", Action::Reconcile("move"))?;
            assert_eq!(sim.history("home", Record::Writers)?, ["standby"]);
            assert_eq!(sim.history("home", Record::PeakWriters)?, ["1"]);
            assert_eq!(sim.history("home", Record::Effects)?, ["activate:standby"]);
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E13"]
async fn preserve_pairing_consent() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("standby", Role::Standby),
        ("phone", Role::Phone),
        ("worker", Role::Worker),
    ])
    .await?;
    sim.act("home", Action::Start("t", "worker"))?;
    sim.act("home", Action::Restrict("secrets", "denied"))?;
    sim.act("home", Action::MoveHome("standby"))?;
    sim.sync("phone").await?;
    assert_eq!(sim.history("standby", Record::Running)?, ["t"]);
    assert_eq!(
        sim.history("standby", Record::Paired("phone"))?,
        ["trusted"]
    );
    assert_eq!(
        sim.history("standby", Record::Disclosures)?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("standby", Record::Grants("approve devices"))?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("standby", Record::Prompts)?,
        ["transfer secrets", "approve devices"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E14"]
async fn confirm_manual_takeover() -> Result<(), Box<dyn std::error::Error>> {
    for condition in [
        "unauthenticated",
        "cancelled",
        "stale",
        "unfenced",
        "confirmed",
    ] {
        let mut sim = support::fleet(&[("standby", Role::Standby)]).await?;
        sim.kill("home");
        sim.advance(std::time::Duration::from_secs(60)).await;
        assert_eq!(
            sim.history("standby", Record::Writers)?,
            Vec::<String>::new()
        );
        sim.act("standby", Action::ManualRecovery(condition))?;
        if condition == "confirmed" {
            assert_eq!(sim.history("standby", Record::Writers)?, ["standby"]);
            assert_eq!(sim.history("standby", Record::Fenced)?, ["home"]);
        } else {
            assert_eq!(
                sim.history("standby", Record::Writers)?,
                Vec::<String>::new()
            );
            assert_eq!(sim.history("standby", Record::Refusals)?, [condition]);
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E15"]
async fn race_home_claims() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("standby", Role::Standby), ("worker", Role::Worker)]).await?;
    sim.partition("home", "standby");
    sim.act("standby", Action::Claim("epoch1"))?;
    sim.act("home", Action::Claim("epoch1"))?;
    sim.heal("home", "standby");
    sim.act("worker", Action::Invoke("t", "deploy"))?;
    assert_eq!(
        sim.history("worker", Record::Effects)?,
        Vec::<String>::new()
    );
    sim.act("home", Action::Select("standby"))?;
    assert_eq!(
        sim.history("worker", Record::Effects)?,
        Vec::<String>::new()
    );
    sim.act("standby", Action::Fence("home"))?;
    sim.act("worker", Action::Replay("deploy"))?;
    assert_eq!(sim.history("worker", Record::Effects)?, ["deploy"]);
    assert_eq!(sim.history("standby", Record::Writers)?, ["standby"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E16"]
async fn recover_failed_update() -> Result<(), Box<dyn std::error::Error>> {
    for point in ["download", "copy", "install"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Start("t", "worker"))?;
        sim.act("worker", Action::CrashAt(point))?;
        sim.act("home", Action::Update("worker", "v2"))?;
        sim.restart("worker");
        sim.sync("worker").await?;
        assert_eq!(sim.history("worker", Record::Version)?, ["v1"]);
        assert_eq!(sim.history("home", Record::Running)?, ["t"]);
        assert_eq!(sim.history("home", Record::Recovery("update"))?, ["retry"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E18"]
async fn restore_ordered_steps() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("standby", Role::Standby), ("view", Role::Phone)]).await?;
    sim.act("home", Action::MoveHome("standby"))?;
    for step in ["tasks", "projects", "list", "live", "final", "startup"] {
        sim.act("home", Action::AdvanceMove(step))?;
        sim.restart("view");
        sim.sync("view").await?;
        assert_eq!(sim.history("view", Record::MoveStage)?, [step]);
    }
    assert_eq!(
        sim.history("view", Record::Steps)?,
        ["tasks", "projects", "list", "live", "final", "startup"]
    );
    for phase in ["checking", "installing", "cloning", "starting"] {
        sim.act("standby", Action::AdvanceMove(phase))?;
        sim.sync("view").await?;
        assert_eq!(sim.history("view", Record::ReceiverProgress)?, [phase]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E19"]
async fn survive_slow_phone_read() -> Result<(), Box<dyn std::error::Error>> {
    for platform in ["iOS", "Android"] {
        let mut sim = support::fleet(&[("phone", Role::Phone)]).await?;
        sim.act("phone", Action::Attach(platform))?;
        sim.act("home", Action::Publish("card", "large"))?;
        sim.act("phone", Action::Fault("slow stream"))?;
        sim.act("phone", Action::Answer("large", "yes"))?;
        sim.partition("home", "phone");
        sim.advance(std::time::Duration::from_secs(60)).await;
        assert_eq!(sim.history("phone", Record::LastContact)?, ["home:0"]);
        sim.heal("home", "phone");
        sim.sync("phone").await?;
        assert_eq!(sim.history("home", Record::Decisions)?, ["large:yes"]);
        assert_eq!(sim.liveness("phone"), Some(Liveness::Online));
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending I07-E20"]
async fn switch_phone_homes() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("phone", Role::Phone), ("second", Role::Standby)]).await?;
    sim.act("phone", Action::Attach("home"))?;
    sim.act("home", Action::Publish("a", "1"))?;
    sim.act("phone", Action::Attach("second"))?;
    sim.act("second", Action::Publish("b", "1"))?;
    sim.act("home", Action::Replay("a"))?;
    sim.act("phone", Action::Answer("a", "yes"))?;
    assert_eq!(sim.history("phone", Record::Unread)?, ["b:1"]);
    assert_eq!(
        sim.history("home", Record::Decisions)?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("second", Record::Decisions)?,
        Vec::<String>::new()
    );
    assert_eq!(sim.executions("phone"), 0);
    Ok(())
}
