mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
async fn trace_verified_outcome() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    sim.act("home", Action::CreateProject("app", "fast search"))?;
    sim.act("home", Action::Configure("spec", "docs/spec.md"))?;
    sim.act("home", Action::Require("t", "under 10ms"))?;
    sim.act("home", Action::Dispatch("app", "t"))?;
    sim.act("worker", Action::Check("t", "passed"))?;
    sim.act("worker", Action::Finish("t"))?;
    assert_eq!(
        sim.history("home", Record::Evidence("t"))?,
        ["fast search", "under 10ms", "passed", "docs/spec.md"]
    );
    assert_eq!(sim.history("home", Record::ChangedFiles)?, ["docs/spec.md"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn restore_project_memory() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
    sim.act("home", Action::Dispatch("app", "t"))?;
    sim.act("worker", Action::Check("index", "failed"))?;
    sim.act("view", Action::Resolve("t", "scan"))?;
    sim.kill("home");
    sim.restart("home");
    sim.act("view", Action::Select("app"))?;
    assert_eq!(
        sim.history("view", Record::Recall("app"))?,
        ["index:failed", "scan:decision"]
    );
    assert_eq!(
        sim.history("view", Record::Instructions("app"))?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn scope_personal_promotion() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
    sim.act("view", Action::Instruct("A", "private fact"))?;
    orbist_engine::work::set_preference_learning(sim.coordinator(), true)?;
    sim.act("view", Action::Suggest("A", "concise"))?;
    sim.act("view", Action::PromotePreference("concise"))?;
    assert_eq!(sim.history("home", Record::Prompts)?, ["concise"]);
    assert_eq!(
        sim.history("view", Record::Preferences("B"))?,
        Vec::<String>::new()
    );
    sim.act("view", Action::Approve("concise", "personal"))?;
    sim.act("view", Action::Select("B"))?;
    assert_eq!(sim.history("view", Record::Preferences("B"))?, ["concise"]);
    assert_eq!(
        sim.history("view", Record::Recall("B"))?,
        Vec::<String>::new()
    );
    assert_eq!(
        sim.history("view", Record::Instructions("B"))?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn complete_quiet_fix() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker), ("view", Role::Phone)]).await?;
    sim.act("home", Action::Grant("fix", "edit+check"))?;
    sim.act("view", Action::Dispatch("app", "fix"))?;
    sim.act("worker", Action::Edit("src", "fixed"))?;
    sim.act("worker", Action::Check("fix", "passed"))?;
    sim.act("worker", Action::Finish("fix"))?;
    assert_eq!(sim.history("home", Record::Completed)?, ["fix"]);
    assert_eq!(sim.history("home", Record::Evidence("fix"))?, ["passed"]);
    assert_eq!(sim.history("view", Record::Prompts)?, Vec::<String>::new());
    assert_eq!(sim.history("view", Record::Unread)?, Vec::<String>::new());
    sim.act("worker", Action::Invoke("fix", "deploy"))?;
    assert_eq!(sim.history("view", Record::Prompts)?, ["deploy"]);
    assert_eq!(sim.history("home", Record::Held)?, ["deploy"]);
    assert_eq!(
        sim.history("worker", Record::Effects)?,
        Vec::<String>::new()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn guard_context_sync() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["unsupported", "revoked", "wrong pin", "foreign tailnet"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.partition("home", "worker");
        sim.act("home", Action::Instruct("app", "private"))?;
        sim.act("worker", Action::IdentityFault(fault))?;
        sim.heal("home", "worker");
        sim.act("worker", Action::OpenHistory("app"))?;
        sim.act("worker", Action::Replay("stale correction"))?;
        assert_eq!(
            sim.history("worker", Record::Disclosures)?,
            Vec::<String>::new()
        );
        assert_eq!(
            sim.history("home", Record::Instructions("app"))?,
            ["private"]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn resume_after_interrupted_fix() -> Result<(), Box<dyn std::error::Error>> {
    for point in ["before checks", "after completion"] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Dispatch("app", "t"))?;
        sim.act("worker", Action::CrashAt(point))?;
        sim.act("worker", Action::Edit("src", "fixed"))?;
        sim.act("worker", Action::Check("t", "passed"))?;
        sim.act("worker", Action::Finish("t"))?;
        sim.restart("worker");
        sim.act("home", Action::Reconcile("t"))?;
        assert_eq!(sim.history("worker", Record::File("src"))?, ["fixed"]);
        assert_eq!(sim.history("worker", Record::Effects)?, ["edit:src"]);
        assert_eq!(sim.history("home", Record::Evidence("t"))?, ["passed"]);
        assert_eq!(sim.history("home", Record::Completed)?, ["t"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn separate_project_evidence_after_restart() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
    for (project, task, choice) in [("A", "one", "scan"), ("B", "two", "cache")] {
        sim.act("home", Action::Dispatch(project, task))?;
        sim.act("worker", Action::Check("index", "failed"))?;
        sim.act("view", Action::Resolve(task, choice))?;
    }
    sim.kill("home");
    sim.restart("home");
    for (project, decision) in [("B", "cache:decision"), ("A", "scan:decision")] {
        sim.act("view", Action::Select(project))?;
        assert_eq!(
            sim.history("view", Record::Recall(project))?,
            ["index:failed", decision]
        );
        assert_eq!(
            sim.history("view", Record::Instructions(project))?,
            Vec::<String>::new()
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn remember_late_decision_in_original_project() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("view", Role::Phone), ("worker", Role::Worker)]).await?;
    sim.act("home", Action::Dispatch("A", "one"))?;
    sim.act("home", Action::Dispatch("B", "two"))?;
    sim.act("view", Action::Resolve("one", "scan"))?;
    sim.kill("home");
    sim.restart("home");
    assert_eq!(
        sim.history("view", Record::Recall("B"))?,
        Vec::<String>::new()
    );
    assert_eq!(sim.history("view", Record::Recall("A"))?, ["scan:decision"]);
    Ok(())
}
