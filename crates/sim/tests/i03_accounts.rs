mod support;
use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

#[tokio::test(start_paused = true)]
async fn restrict_account_hosts() -> Result<(), Box<dyn std::error::Error>> {
    for change in ["disabled", "removed"] {
        let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
        sim.act("home", Action::Account("pro", "left"))?;
        sim.act("home", Action::Pin("t", "left", "pro", "large"))?;
        sim.act("home", Action::Prepare("t"))?;
        sim.act("home", Action::Restrict("pro", change))?;
        sim.act("home", Action::Launch("t"))?;
        assert_eq!(sim.history("home", Record::Queue)?, ["t"]);
        assert_eq!(sim.history("home", Record::Refusals)?, [change]);
        assert_eq!(sim.history("home", Record::Launches)?, Vec::<String>::new());
        assert_eq!(sim.executions("left") + sim.executions("right"), 0);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn race_spent_answer() -> Result<(), Box<dyn std::error::Error>> {
    for point in ["before commit", "after commit"] {
        let mut sim = support::fleet(&[
            ("view", Role::Phone),
            ("tablet", Role::Phone),
            ("worker", Role::Worker),
        ])
        .await?;
        sim.act("home", Action::Hold("t", "spent"))?;
        sim.act("home", Action::CrashAt(point))?;
        sim.act(
            "home",
            Action::RaceAnswers("t", "view:continue", "tablet:continue"),
        )?;
        sim.restart("home");
        sim.act("view", Action::Replay("t"))?;
        sim.act("tablet", Action::Replay("t"))?;
        sim.sync("worker").await?;
        assert_eq!(sim.history("home", Record::Decisions)?, ["t:continue"]);
        assert_eq!(sim.history("home", Record::Launches)?, ["t"]);
        assert_eq!(sim.executions("worker"), 1);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn order_quota_resets() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::Quota("pro", "old", "30"))?;
    sim.partition("home", "right");
    sim.act("home", Action::Quota("pro", "reset", "100"))?;
    sim.act("left", Action::Spend("pro", "a", "40"))?;
    sim.heal("home", "right");
    sim.act("right", Action::Quota("pro", "old", "30"))?;
    sim.act("right", Action::Spend("pro", "b", "10"))?;
    sim.act("left", Action::Replay("a"))?;
    assert_eq!(sim.history("home", Record::Remaining("pro"))?, ["50"]);
    assert_eq!(sim.history("home", Record::Charges("pro"))?, ["a", "b"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reject_foreign_reader() -> Result<(), Box<dyn std::error::Error>> {
    for fault in ["wrong pin", "foreign tailnet", "incompatible reader"] {
        let mut sim = support::fleet(&[("reader", Role::Worker), ("worker", Role::Worker)]).await?;
        sim.act("home", Action::Hold("t", "unknown quota"))?;
        sim.act("reader", Action::IdentityFault(fault))?;
        sim.act("reader", Action::Quota("pro", "now", "100"))?;
        sim.act("home", Action::Launch("t"))?;
        assert_eq!(sim.history("home", Record::Remaining("pro"))?, ["unknown"]);
        assert_eq!(sim.history("home", Record::Queue)?, ["t"]);
        assert_eq!(sim.history("home", Record::Launches)?, Vec::<String>::new());
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn bind_antigravity_roles() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    for account in ["personal", "team"] {
        sim.act("home", Action::Account(account, "worker"))?;
    }
    let roles = [
        "global:first mate",
        "alpha:first mate",
        "beta:first mate",
        "alpha:crew",
    ];
    for role in roles {
        sim.act(
            "home",
            Action::BindRole(role, "agy acp", "personal", "gemini"),
        )?;
        sim.act("home", Action::Launch(role))?;
        assert_eq!(
            sim.history("worker", Record::Selection(role))?,
            ["worker", "personal", "gemini"]
        );
    }
    sim.act(
        "home",
        Action::BindRole("alpha:first mate", "agy acp", "team", "gemini"),
    )?;
    sim.act("home", Action::Turn("alpha:first mate", "continue"))?;
    for role in roles {
        let account = if role == "alpha:first mate" {
            "team"
        } else {
            "personal"
        };
        assert_eq!(
            sim.history("home", Record::RoleBinding(role))?,
            ["agy acp", account, "gemini"]
        );
        assert_eq!(
            sim.history("worker", Record::Selection(role))?,
            ["worker", account, "gemini"]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn recheck_project_scope() -> Result<(), Box<dyn std::error::Error>> {
    for (project, narrow) in [("alpha", false), ("beta", false), ("alpha", true)] {
        let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
        sim.act("home", Action::Account("pro", "worker"))?;
        sim.act("home", Action::Account("spare", "worker"))?;
        sim.act("home", Action::UseOn("pro", "alpha"))?;
        sim.act("home", Action::ProjectTask("t", project))?;
        sim.act("home", Action::Pin("t", "worker", "pro", "large"))?;
        sim.act("home", Action::Prepare("t"))?;
        if narrow {
            sim.act("home", Action::UseOn("pro", "beta"))?;
        }
        sim.restart("home");
        sim.act("home", Action::Launch("t"))?;
        if project == "alpha" && !narrow {
            assert_eq!(sim.executions("worker"), 1);
            assert_eq!(
                sim.history("worker", Record::Selection("t"))?,
                ["worker", "pro", "large"]
            );
        } else {
            assert_eq!(sim.executions("worker"), 0);
            assert_eq!(sim.history("home", Record::Queue)?, ["t"]);
            assert_eq!(
                sim.history("worker", Record::Disclosures)?,
                [] as [String; 0]
            );
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn isolate_model_refresh() -> Result<(), Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    for account in ["old", "new"] {
        sim.act("home", Action::Account(account, "worker"))?;
    }
    sim.act("home", Action::ModelList("old", "large"))?;
    sim.act("home", Action::Pin("t", "worker", "old", "large"))?;
    sim.act("home", Action::Pin("t", "worker", "new", "large"))?;
    sim.act("home", Action::ModelList("new", "small"))?;
    sim.act("home", Action::ModelList("old", "large"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(
        sim.history("home", Record::AvailableModels("new"))?,
        ["small"]
    );
    assert_eq!(sim.history("home", Record::Queue)?, ["t"]);
    assert_eq!(sim.executions("worker"), 0);
    sim.act("home", Action::SwitchModel("t", "small"))?;
    sim.act("home", Action::Launch("t"))?;
    assert_eq!(
        sim.history("worker", Record::Selection("t"))?,
        ["worker", "new", "small"]
    );
    sim.act("worker", Action::Spend("new", "t", "1"))?;
    assert_eq!(sim.history("home", Record::Charges("new"))?, ["t"]);
    assert_eq!(
        sim.history("home", Record::Charges("old"))?,
        [] as [String; 0]
    );
    Ok(())
}

async fn route_fixture(mode: &str) -> Result<orbist_sim::Sim, Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    for (source, account, model) in [
        ("local", "team", "large"),
        ("upstream", "personal", "medium"),
        ("local", "disabled", "cheap"),
    ] {
        sim.act("home", Action::Account(account, "worker"))?;
        sim.act("home", Action::RouteOption(source, account, model))?;
    }
    sim.act("home", Action::Restrict("disabled", "disabled"))?;
    sim.act("home", Action::RouteJob("t", mode, "high", "build"))?;
    Ok(sim)
}

#[tokio::test(start_paused = true)]
async fn explain_each_mode() -> Result<(), Box<dyn std::error::Error>> {
    for (mode, account, model) in [
        ("Active", "team", "large"),
        ("Preview", "personal", "medium"),
        ("Upstream", "personal", "medium"),
    ] {
        for (sample, certainty) in [
            ("unknown", "unknown"),
            ("stale", "stale"),
            ("0", "exhausted"),
        ] {
            let mut sim = route_fixture(mode).await?;
            sim.act("home", Action::Quota(account, "now", sample))?;
            sim.act("home", Action::Prepare("t"))?;
            let explanation = sim.history("home", Record::RouteExplanation("t"))?;
            for field in [
                mode,
                account,
                model,
                "high",
                "build",
                "skipped:disabled",
                certainty,
                "wait:quota",
            ] {
                assert!(
                    explanation.iter().any(|value| value == field),
                    "{explanation:?} missing {field}"
                );
            }
            assert_eq!(
                explanation
                    .iter()
                    .any(|value| value == "comparison:team:large"),
                mode == "Preview"
            );
            assert_eq!(sim.executions("worker"), 0);
            sim.act("home", Action::Quota(account, "reset", "100"))?;
            sim.act("home", Action::Prepare("t"))?;
            let ready = sim.history("home", Record::RouteExplanation("t"))?;
            assert!(ready.iter().any(|value| value == "known:100"));
            assert!(!ready.iter().any(|value| value.starts_with("wait:")));
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn compare_route_usage() -> Result<(), Box<dyn std::error::Error>> {
    for (mode, account, model) in [
        ("Active", "team", "large"),
        ("Preview", "personal", "medium"),
        ("Upstream", "personal", "medium"),
    ] {
        for estimate in ["9", "10", "11"] {
            let mut sim = route_fixture(mode).await?;
            sim.act("home", Action::Quota(account, "now", "100"))?;
            sim.act("home", Action::Limit("t", "budget", "10"))?;
            sim.act("home", Action::Estimate("t", estimate))?;
            sim.act("home", Action::Launch("t"))?;
            if estimate == "11" {
                assert_eq!(sim.executions("worker"), 0);
                assert_eq!(
                    sim.history("home", Record::Blocked("t"))?,
                    ["budget", "11", "10"]
                );
                assert_eq!(sim.history("home", Record::UsageReport)?, [] as [String; 0]);
            } else {
                assert_eq!(sim.executions("worker"), 1);
                assert_eq!(
                    sim.history("worker", Record::Selection("t"))?,
                    ["worker", account, model]
                );
                sim.act("worker", Action::Spend(account, "t", "8"))?;
                sim.act("worker", Action::Replay("t"))?;
                assert_eq!(
                    sim.history("home", Record::UsageReport)?,
                    [format!("t:{account}:{model}:8")]
                );
            }
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn duplicate_charge_after_restart_is_account_scoped() -> Result<(), Box<dyn std::error::Error>>
{
    let mut sim = support::fleet(&[("a", Role::Worker), ("b", Role::Worker)]).await?;
    for account in ["personal", "work"] {
        sim.act("home", Action::Quota(account, "now", "100"))?;
    }
    sim.act("a", Action::Spend("personal", "turn-1", "70"))?;
    sim.kill("home");
    sim.restart("home");
    sim.act("b", Action::Spend("work", "turn-1", "20"))?;
    sim.act("a", Action::Spend("personal", "turn-1", "70"))?;
    for (account, left) in [("personal", "30"), ("work", "80")] {
        assert_eq!(sim.history("home", Record::Remaining(account))?, [left]);
        assert_eq!(sim.history("home", Record::Charges(account))?, ["turn-1"]);
    }
    Ok(())
}
