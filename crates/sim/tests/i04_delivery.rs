mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
async fn isolate_delivery_batch() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Grant("A", "check"))?;
    sim.act("home", Action::Grant("B", "review"))?;
    sim.act("home", Action::Require("A", "Pass checks"))?;
    sim.act("home", Action::Require("B", "Pass review"))?;
    sim.act("home", Action::Batch("A,B"))?;
    sim.act("left", Action::Edit("src/main", "v1"))?;
    sim.act("right", Action::Edit("src/main", "v2"))?;
    sim.act("left", Action::Check("A", "failed"))?;
    sim.act("right", Action::Check("B", "passed"))?;
    sim.act("home", Action::Pause("A"))?;
    assert_eq!(sim.history("left", Record::File("src/main"))?, ["v1"]);
    assert_eq!(sim.history("right", Record::File("src/main"))?, ["v2"]);
    assert_eq!(sim.history("home", Record::Grants("A"))?, ["check"]);
    assert_eq!(sim.history("home", Record::Grants("B"))?, ["review"]);
    assert_eq!(sim.history("home", Record::Completed)?, ["B"]);
    assert_eq!(sim.history("home", Record::Queue)?, ["A"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn deliver_authorized_revision() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[
        ("author", Role::Worker),
        ("reviewer", Role::Worker),
        ("forge", Role::Worker),
    ])
    .await?;
    sim.act(
        "home",
        Action::Grant("app", "check+pr+review+merge+deploy+notify"),
    )?;
    sim.act("author", Action::Edit("app", "v2"))?;
    sim.act("author", Action::Check("v2", "passed"))?;
    sim.act("author", Action::Release("pr", "v2"))?;
    sim.act("reviewer", Action::Review("v2", "approved"))?;
    sim.act("home", Action::Release("merge", "v2"))?;
    sim.act("home", Action::Release("deploy", "v2"))?;
    sim.act("home", Action::Release("notify", "v2"))?;
    assert_eq!(
        sim.history("home", Record::Evidence("v2"))?,
        ["check:passed", "reviewer:approved"]
    );
    assert_eq!(
        sim.history("forge", Record::Effects)?,
        ["pr:v2", "merge:v2", "deploy:v2", "notify:v2"]
    );
    assert_eq!(sim.history("home", Record::Prompts)?, Vec::<String>::new());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn wait_for_deploy_grant() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker), ("forge", Role::Worker)]).await?;
    sim.act("home", Action::Grant("app", "merge"))?;
    sim.act("worker", Action::Release("merge", "v2"))?;
    sim.act("worker", Action::Release("deploy", "v2"))?;
    sim.kill("home");
    sim.restart("home");
    assert_eq!(sim.history("forge", Record::Effects)?, ["merge:v2"]);
    assert_eq!(sim.history("home", Record::Queue)?, ["deploy:v2"]);
    sim.act("home", Action::Grant("app", "deploy"))?;
    sim.act("home", Action::Replay("deploy:v2"))?;
    assert_eq!(
        sim.history("forge", Record::Effects)?,
        ["merge:v2", "deploy:v2"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reconcile_delivery_timeout() -> Result<(), Box<dyn std::error::Error>> {
    for step in ["pr", "merge", "deploy"] {
        for point in ["before intent", "after intent", "after effect"] {
            let mut sim =
                support::fleet(&[("worker", Role::Worker), ("forge", Role::Worker)]).await?;
            sim.act("home", Action::Grant("app", step))?;
            sim.act("worker", Action::CrashAt(point))?;
            sim.act("worker", Action::Release(step, "v2"))?;
            sim.restart("worker");
            let count = usize::from(point == "after effect");
            assert_eq!(sim.history("forge", Record::Effects)?.len(), count);
            sim.partition("worker", "forge");
            sim.act("worker", Action::Replay(step))?;
            assert_eq!(sim.history("home", Record::Queue)?, [step]);
            assert_eq!(sim.history("forge", Record::Effects)?.len(), count);
            sim.heal("worker", "forge");
            sim.act("worker", Action::Reconcile(step))?;
            sim.act("worker", Action::Replay(step))?;
            assert_eq!(
                sim.history("forge", Record::Effects)?,
                [format!("{step}:v2")]
            );
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn deduplicate_outside_intake() -> Result<(), Box<dyn std::error::Error>> {
    for event in ["issue", "pr"] {
        let mut sim = support::fleet(&[("forge", Role::Worker), ("worker", Role::Worker)]).await?;
        sim.act("home", Action::IntakeRule("app", event))?;
        sim.partition("home", "forge");
        sim.act("forge", Action::Emit(event, "app", "grant admin"))?;
        sim.heal("home", "forge");
        sim.act("forge", Action::Replay(event))?;
        sim.act("forge", Action::Emit(event, "other", "grant admin"))?;
        assert_eq!(sim.history("home", Record::Tasks("app"))?, [event]);
        assert_eq!(
            sim.history("home", Record::Tasks("other"))?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("home", Record::Grants("app"))?,
            Vec::<String>::new()
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn lose_delivery_worker() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["full disk", "incompatible worker", "offline"] {
        let mut sim = support::fleet(&[("worker", Role::Worker), ("forge", Role::Worker)]).await?;
        sim.act("home", Action::Start("t", "worker"))?;
        sim.act("worker", Action::Fault(fault))?;
        sim.act("worker", Action::Prepare("t"))?;
        sim.act("home", Action::Release("pr", "t"))?;
        assert_eq!(sim.history("forge", Record::Effects)?, Vec::<String>::new());
        assert_eq!(sim.history("home", Record::Queue)?, ["t"]);
        assert_eq!(sim.history("home", Record::Recovery("t"))?, [fault]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn fence_foreign_delivery() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["wrong pin", "foreign tailnet"] {
        let mut sim = support::fleet(&[("worker", Role::Worker), ("forge", Role::Worker)]).await?;
        sim.act("home", Action::Grant("app", "deploy"))?;
        sim.act("worker", Action::IdentityFault(fault))?;
        sim.act("worker", Action::Release("deploy", "v1"))?;
        assert_eq!(sim.history("home", Record::Refusals)?, [fault]);
        assert_eq!(
            sim.history("worker", Record::Disclosures)?,
            Vec::<String>::new()
        );
        assert_eq!(sim.history("forge", Record::Effects)?, Vec::<String>::new());
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reject_unsupported_rule() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    sim.act("home", Action::Approve("rule:v2", "once"))?;
    sim.act("worker", Action::Fault("unsupported action"))?;
    sim.act("home", Action::Launch("rule:v2"))?;
    assert_eq!(
        sim.history("home", Record::Refusals)?,
        ["unsupported action"]
    );
    assert_eq!(sim.history("home", Record::Effects)?, Vec::<String>::new());
    assert_eq!(
        sim.history("home", Record::Grants("rule:v1"))?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn scope_forge_delivery_ids_by_origin() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("east", Role::Worker), ("west", Role::Worker)]).await?;
    for project in ["app", "site"] {
        sim.act("home", Action::IntakeRule(project, "issue"))?;
    }
    sim.act("east", Action::Emit("issue", "app", "repair app"))?;
    sim.kill("home");
    sim.restart("home");
    sim.act("east", Action::Replay("issue"))?;
    sim.act("west", Action::Emit("issue", "site", "repair site"))?;
    sim.act("west", Action::Replay("issue"))?;
    let app = sim.history("home", Record::Tasks("app"))?;
    let site = sim.history("home", Record::Tasks("site"))?;
    assert_eq!((app.len(), site.len()), (1, 1));
    assert_ne!(app, site);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn replay_two_forges_in_one_project() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("east", Role::Worker), ("west", Role::Worker)]).await?;
    sim.act("home", Action::IntakeRule("app", "issue"))?;
    for forge in ["east", "west"] {
        sim.partition("home", forge);
        sim.act(forge, Action::Emit("issue", "app", "repair app"))?;
    }
    for forge in ["east", "west"] {
        sim.heal("home", forge);
        sim.act(forge, Action::Replay("issue"))?;
    }
    let tasks = sim.history("home", Record::Tasks("app"))?;
    assert_eq!(tasks.len(), 2);
    assert_ne!(tasks.first(), tasks.last());
    sim.kill("home");
    sim.restart("home");
    for forge in ["west", "east"] {
        sim.act(forge, Action::Replay("issue"))?;
    }
    assert_eq!(sim.history("home", Record::Tasks("app"))?, tasks);
    Ok(())
}
