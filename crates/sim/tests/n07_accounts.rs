mod support;

use orbist_protocol::Role;
use orbist_sim::{
    Sim,
    journey::{Action, Record},
};
use std::time::Duration;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

async fn accounts(names: &[&str]) -> Result<Sim> {
    let mut sim = support::fleet(&[("worker", Role::Worker)]).await?;
    for name in names {
        sim.act("worker", Action::SignIn(name, "accept"))?;
        sim.act("home", Action::PoolWindow(name, "gemini", "daily", 80, 60))?;
    }
    Ok(sim)
}

#[tokio::test(start_paused = true)]
async fn isolate_pool_samples() -> Result {
    let mut sim = accounts(&["a", "b"]).await?;
    sim.act("home", Action::PoolWindow("a", "claude", "daily", 50, 90))?;
    sim.act("home", Action::PoolWindow("a", "gemini", "daily", 0, 60))?;
    assert_eq!(
        sim.history("home", Record::PoolWindows("a", "claude"))?,
        ["daily:50@90"]
    );
    assert_eq!(
        sim.history("home", Record::PoolWindows("b", "gemini"))?,
        ["daily:80@60"]
    );
    sim.act("home", Action::SelectAccount("crew", "gemini", "Auto"))?;
    assert_eq!(sim.history("home", Record::AccountRank("crew"))?, ["b"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn retain_window_evidence() -> Result {
    let mut sim = accounts(&["a", "b"]).await?;
    for (account, pool) in [("a", "codex"), ("b", "claude")] {
        sim.act("home", Action::PoolWindow(account, pool, "5h", 70, 18000))?;
        sim.act(
            "home",
            Action::PoolWindow(account, pool, "weekly", 30, 604_800),
        )?;
    }
    sim.act(
        "home",
        Action::PoolWindow("b", "claude", "extra", 7, 604_800),
    )?;
    sim.kill("home");
    sim.restart("home");
    assert_eq!(
        sim.history("home", Record::PoolWindows("a", "codex"))?,
        ["5h:70@18000", "weekly:30@604800"]
    );
    assert_eq!(
        sim.history("home", Record::PoolWindows("b", "claude"))?,
        ["5h:70@18000", "weekly:30@604800", "extra:7@604800"]
    );
    sim.act("home", Action::RateHeader("a", "codex", 0, 900))?;
    sim.act("home", Action::SelectAccount("crew", "codex", "Auto"))?;
    assert_eq!(
        sim.history("home", Record::AccountRank("crew"))?,
        [] as [String; 0]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn filter_before_ranking() -> Result {
    for (key, value) in [
        ("enabled", "false"),
        ("signed_in", "false"),
        ("use_on", "other"),
        ("cooldown", "manual"),
        ("active", "1"),
        ("host", "ineligible"),
        ("headroom", "9"),
    ] {
        for mode in ["Auto", "Pinned:a"] {
            let mut sim = accounts(&["a"]).await?;
            sim.act("home", Action::Demand("crew", "tokens", "10"))?;
            sim.act("home", Action::AccountMetric("a", "cap", "1"))?;
            if mode == "Pinned:a" {
                sim.act("home", Action::AccountMetric("a", "reserve", "interactive"))?;
            }
            sim.act("home", Action::SelectAccount("crew", "gemini", mode))?;
            assert_eq!(sim.history("home", Record::AccountRank("crew"))?, ["a"]);
            if key == "headroom" {
                sim.act("home", Action::PoolWindow("a", "gemini", "daily", 9, 60))?;
            } else {
                sim.act("home", Action::AccountMetric("a", key, value))?;
            }
            sim.act("home", Action::SelectAccount("crew", "gemini", mode))?;
            assert_eq!(
                sim.history("home", Record::AccountRank("crew"))?,
                [] as [String; 0],
                "{key} {mode}"
            );
            assert_eq!(sim.history("home", Record::Launches)?, [] as [String; 0]);
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn protect_reserved_accounts() -> Result {
    for (task, mode, winner) in [
        ("crew", "Auto", "b"),
        ("first-mate", "Auto", "a"),
        ("interactive", "Auto", "a"),
        ("crew", "Pinned:a", "a"),
    ] {
        let mut sim = accounts(&["a", "b"]).await?;
        sim.act("home", Action::AccountMetric("a", "reserve", "interactive"))?;
        sim.act("home", Action::SelectAccount(task, "gemini", mode))?;
        assert_eq!(sim.history("home", Record::Account(task))?, [winner]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn replay_account_order() -> Result {
    let keys = [
        ("burn", "1", "5"),
        ("reset", "20", "50"),
        ("holder", "local", "remote"),
        ("warm", "worktree", "cold"),
        ("active", "0", "1"),
        ("priority", "9", "1"),
        ("last_used", "1", "9"),
    ];
    for warm in ["worktree", "session"] {
        for names in [["a", "b"], ["b", "a"]] {
            for start in 0..=keys.len() {
                let mut sim = accounts(&names).await?;
                for (index, &(key, better, worse)) in keys.iter().enumerate().skip(start) {
                    let better = if key == "warm" { warm } else { better };
                    let (a, b) = if index == start {
                        (worse, better)
                    } else {
                        (better, worse)
                    };
                    sim.act("home", Action::AccountMetric("a", key, a))?;
                    sim.act("home", Action::AccountMetric("b", key, b))?;
                }
                sim.act("home", Action::SelectAccount("crew", "gemini", "Auto"))?;
                let order = if start == keys.len() {
                    ["a", "b"]
                } else {
                    ["b", "a"]
                };
                assert_eq!(sim.history("home", Record::AccountRank("crew"))?, order);
                assert_eq!(sim.history("home", Record::Judgments)?, ["0"]);
                assert_eq!(sim.history("home", Record::SelectionTokens)?, ["0"]);
            }
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn spread_concurrent_crew() -> Result {
    for names in [&["a", "b"][..], &["a"][..]] {
        let mut sim = accounts(names).await?;
        for name in names {
            sim.act("home", Action::AccountMetric(name, "cap", "1"))?;
        }
        sim.act("home", Action::RaceCrew("first", "second", "gemini"))?;
        let mut bindings = sim.history("home", Record::Account("first"))?;
        bindings.extend(sim.history("home", Record::Account("second"))?);
        bindings.sort();
        assert_eq!(bindings, names);
        assert_eq!(sim.history("home", Record::Queue)?.len(), 2 - names.len());
    }
    Ok(())
}

async fn active_turn(mode: &str) -> Result<Sim> {
    let mut sim = accounts(&["a", "b", "c"]).await?;
    sim.act("home", Action::PoolWindow("a", "claude", "daily", 70, 90))?;
    sim.act("home", Action::PoolWindow("b", "gemini", "daily", 40, 20))?;
    sim.act("home", Action::PoolWindow("c", "gemini", "daily", 75, 120))?;
    sim.act("home", Action::SelectAccount("crew", "gemini", mode))?;
    sim.act("home", Action::SaveProgress("crew", "confirmed"))?;
    sim.act("home", Action::NextTurn("crew"))?;
    assert_eq!(
        sim.history("home", Record::TurnBindings("crew"))?,
        ["a:confirmed"]
    );
    Ok(sim)
}

#[tokio::test(start_paused = true)]
async fn fail_over_next_turn() -> Result {
    for mode in ["Auto", "Pinned:a:failover"] {
        for cause in ["quota", "rate-limit", "auth"] {
            let mut sim = active_turn(mode).await?;
            sim.act("home", Action::CutOff("crew", cause))?;
            assert_eq!(
                sim.history("home", Record::TurnBindings("crew"))?,
                ["a:confirmed"]
            );
            assert_eq!(
                sim.history("home", Record::PoolWindows("a", "claude"))?,
                ["daily:70@90"]
            );
            sim.act("home", Action::NextTurn("crew"))?;
            assert_eq!(
                sim.history("home", Record::TurnBindings("crew"))?,
                ["a:confirmed", "c:confirmed"]
            );
            sim.advance(Duration::from_secs(59)).await;
            sim.act("home", Action::SelectAccount("probe", "gemini", "Pinned:a"))?;
            assert_eq!(
                sim.history("home", Record::AccountRank("probe"))?,
                [] as [String; 0]
            );
            assert_eq!(
                sim.history("home", Record::PoolWindows("a", "gemini"))?,
                ["daily:0@60"]
            );
            sim.advance(Duration::from_secs(1)).await;
            sim.act("home", Action::PoolWindow("a", "gemini", "daily", 80, 120))?;
            assert_eq!(
                sim.history("home", Record::PoolWindows("a", "gemini"))?,
                ["daily:80@120"]
            );
            sim.act("home", Action::SelectAccount("probe", "gemini", "Pinned:a"))?;
            assert_eq!(sim.history("home", Record::AccountRank("probe"))?, ["a"]);
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn offer_largest_sibling() -> Result {
    for cause in ["quota", "rate-limit", "auth"] {
        let mut sim = active_turn("Pinned:a").await?;
        sim.act("home", Action::CutOff("crew", cause))?;
        sim.act("home", Action::NextTurn("crew"))?;
        assert_eq!(sim.history("home", Record::Held)?, ["crew"]);
        assert_eq!(
            sim.history("home", Record::SwitchOffers("crew"))?,
            ["Switch to c"]
        );
        assert_eq!(
            sim.history("home", Record::TurnBindings("crew"))?,
            ["a:confirmed"]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reject_stale_switch() -> Result {
    let mut sim = active_turn("Pinned:a").await?;
    sim.act("home", Action::CutOff("crew", "quota"))?;
    assert_eq!(
        sim.history("home", Record::SwitchOffers("crew"))?,
        ["Switch to c"]
    );
    for name in ["b", "c"] {
        sim.act("home", Action::AccountMetric(name, "enabled", "false"))?;
    }
    sim.act("home", Action::SelectAccount("crew", "gemini", "Pinned:c"))?;
    assert_eq!(
        sim.history("home", Record::SwitchOffers("crew"))?,
        [] as [String; 0]
    );
    assert_eq!(
        sim.history("home", Record::Blocked("crew"))?,
        ["no eligible sibling"]
    );
    assert_eq!(
        sim.history("home", Record::TurnBindings("crew"))?,
        ["a:confirmed"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn recheck_sibling_after_restart() -> Result {
    let mut sim = active_turn("Auto").await?;
    sim.act("home", Action::CutOff("crew", "rate-limit"))?;
    sim.kill("home");
    sim.restart("home");
    sim.act("home", Action::RateHeader("c", "gemini", 0, 120))?;
    sim.act("home", Action::NextTurn("crew"))?;
    assert_eq!(
        sim.history("home", Record::TurnBindings("crew"))?,
        ["a:confirmed", "b:confirmed"]
    );
    assert_eq!(
        sim.history("home", Record::PoolWindows("a", "gemini"))?,
        ["daily:0@60"]
    );
    assert_eq!(
        sim.history("home", Record::PoolWindows("c", "gemini"))?,
        ["daily:0@120"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reject_delayed_pre_cutoff_sample() -> Result {
    let mut sim = active_turn("Auto").await?;
    sim.act("home", Action::CutOff("crew", "quota"))?;
    sim.advance(Duration::from_secs(59)).await;
    sim.act("home", Action::PoolWindow("a", "gemini", "daily", 80, 60))?;
    sim.act("home", Action::SelectAccount("probe", "gemini", "Pinned:a"))?;
    assert_eq!(
        sim.history("home", Record::PoolWindows("a", "gemini"))?,
        ["daily:0@60"]
    );
    assert_eq!(
        sim.history("home", Record::AccountRank("probe"))?,
        [] as [String; 0]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn resume_pinned_once_at_reset() -> Result {
    let mut sim = active_turn("Pinned:a").await?;
    sim.act("home", Action::CutOff("crew", "quota"))?;
    sim.act("home", Action::NextTurn("crew"))?;
    sim.advance(Duration::from_secs(59)).await;
    sim.act("home", Action::PoolWindow("a", "gemini", "daily", 80, 60))?;
    assert_eq!(sim.history("home", Record::Held)?, ["crew"]);
    sim.kill("home");
    sim.restart("home");
    sim.advance(Duration::from_millis(500)).await;
    assert_eq!(
        sim.history("home", Record::ResumedFrom)?,
        Vec::<String>::new()
    );
    sim.advance(Duration::from_millis(500)).await;
    assert_eq!(
        sim.history("home", Record::TurnBindings("crew"))?,
        ["a:confirmed", "a:confirmed"]
    );
    assert_eq!(
        sim.history("home", Record::SwitchOffers("crew"))?,
        Vec::<String>::new()
    );
    sim.kill("home");
    sim.restart("home");
    sim.advance(Duration::from_secs(60)).await;
    assert_eq!(
        sim.history("home", Record::TurnBindings("crew"))?,
        ["a:confirmed", "a:confirmed"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn standby_resumes_both_held_turns_once_after_the_reset() -> Result {
    let mut sim = support::fleet(&[("standby", Role::Standby), ("witness", Role::Witness)]).await?;
    sim.act("home", Action::PoolWindow("a", "gemini", "daily", 80, 1))?;
    for task in ["crew-z", "crew-a"] {
        sim.act("home", Action::SelectAccount(task, "gemini", "Pinned:a"))?;
        sim.act("home", Action::SaveProgress(task, task))?;
    }
    for task in ["crew-z", "crew-a"] {
        sim.act("home", Action::CutOff(task, "quota"))?;
        sim.act("home", Action::NextTurn(task))?;
    }
    assert_eq!(sim.history("home", Record::Held)?, ["crew-a", "crew-z"]);
    sim.sync("standby").await?;
    sim.kill("home");
    sim.act("standby", Action::Promote)?;
    assert_eq!(sim.history("standby", Record::Writers)?, ["standby"]);
    sim.advance(Duration::from_secs(60)).await;
    assert_eq!(sim.history("standby", Record::Writers)?, ["standby"]);
    for task in ["crew-a", "crew-z"] {
        assert_eq!(
            sim.history("standby", Record::TurnBindings(task))?,
            [format!("a:{task}")]
        );
    }
    sim.restart("home");
    sim.advance(Duration::from_secs(60)).await;
    assert_eq!(sim.history("standby", Record::Writers)?, ["standby"]);
    for task in ["crew-a", "crew-z"] {
        assert_eq!(
            sim.history("standby", Record::TurnBindings(task))?,
            [format!("a:{task}")]
        );
    }
    Ok(())
}
