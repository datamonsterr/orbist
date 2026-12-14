mod support;

use orbist_protocol::Role;
use orbist_sim::journey::{Action, Record};

type Result = std::result::Result<(), Box<dyn std::error::Error>>;
const AGENTS: [&str; 4] = ["global", "project:A", "interactive", "crew"];

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E21"]
async fn isolate_native_drivers() -> Result {
    for (provider, command, root, storage) in [
        ("codex", "codex app-server", "CODEX_HOME", "codex sign-in"),
        ("claude", "claude", "CLAUDE_CONFIG_DIR", "claude sign-in"),
        (
            "antigravity",
            "agy acp",
            "--gemini_dir",
            "AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1",
        ),
    ] {
        let mut sim = support::fleet(&[]).await?;
        for (agent, account) in [("global", "a"), ("crew", "b"), ("project:A", "a")] {
            sim.act("home", Action::ImportLogin(provider, account, "local"))?;
            sim.act("home", Action::LaunchAgent(agent, account))?;
            let dir = if provider == "antigravity" {
                format!("{account}/.gemini")
            } else {
                account.to_owned()
            };
            assert_eq!(
                sim.history("home", Record::Driver(agent))?,
                [
                    command.to_owned(),
                    format!("{root}={dir}"),
                    storage.to_owned()
                ]
            );
        }
        assert_eq!(sim.history("home", Record::Running)?.len(), 3);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E22"]
async fn route_pi_providers() -> Result {
    for provider in [
        "Grok",
        "Kimi Code",
        "Copilot",
        "OpenCode Go",
        "OpenRouter",
        "Amazon Bedrock",
        "api-key",
        "https://example.test/api",
    ] {
        let mut sim = support::fleet(&[]).await?;
        sim.act("home", Action::ImportLogin(provider, "a", "local"))?;
        sim.act("home", Action::LaunchAgent("crew", "a"))?;
        assert_eq!(
            sim.history("home", Record::Driver("crew"))?,
            ["pi", provider]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E23"]
async fn append_scoped_instructions() -> Result {
    let mut sim = support::fleet(&[]).await?;
    sim.act("home", Action::ImportLogin("antigravity", "a", "local"))?;
    for agent in ["global", "project:A", "project:B", "crew"] {
        sim.act("home", Action::Instruct(agent, agent))?;
        sim.act("home", Action::McpBudget(agent, 3, 3))?;
        sim.act("home", Action::LaunchAgent(agent, "a"))?;
        assert_eq!(
            sim.history("home", Record::Driver(agent))?
                .first()
                .map(String::as_str),
            Some("agy acp")
        );
        assert_eq!(
            sim.history("home", Record::AcpRequests(agent))?,
            [format!("_meta.antigravity.systemPrompt.append={agent}")]
        );
        assert_eq!(sim.history("home", Record::ToolBudget(agent))?, ["3/3"]);
        let tools = sim.history("home", Record::McpTools(agent))?;
        assert_eq!(tools.len(), 3);
        assert!(tools.iter().all(|tool| !tool.is_empty()));
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E24"]
async fn hold_oversized_toolset() -> Result {
    for agent in ["global", "project:A"] {
        let mut sim = support::fleet(&[]).await?;
        sim.act("home", Action::ImportLogin("antigravity", "a", "local"))?;
        sim.act("home", Action::McpBudget(agent, 5, 4))?;
        sim.act("home", Action::LaunchAgent(agent, "a"))?;
        assert_eq!(
            sim.history("home", Record::ToolBudget(agent))?,
            ["5/4", "excess:1"]
        );
        assert_eq!(sim.history("home", Record::Held)?, [agent]);
        assert_eq!(sim.history("home", Record::Launches)?, [] as [String; 0]);
        sim.act("home", Action::McpBudget(agent, 5, 5))?;
        sim.act("home", Action::LaunchAgent(agent, "a"))?;
        assert_eq!(sim.history("home", Record::McpTools(agent))?.len(), 5);
        assert_eq!(sim.history("home", Record::Launches)?, [agent]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E25"]
async fn steer_active_acp() -> Result {
    for agent in ["global", "project:A", "crew"] {
        for concurrent in [true, false] {
            let mut sim = support::fleet(&[]).await?;
            sim.act("home", Action::ImportLogin("antigravity", "a", "local"))?;
            if !concurrent {
                sim.act("home", Action::Fault("acp no concurrent prompts"))?;
            }
            sim.act("home", Action::LaunchAgent(agent, "a"))?;
            let initial = sim.history("home", Record::AcpRequests(agent))?.len();
            sim.act("home", Action::Turn(agent, "build"))?;
            sim.act("home", Action::Steer(agent, "test first"))?;
            let mut expected = vec!["session/prompt:build"];
            if !concurrent {
                expected.push("session/cancel");
            }
            expected.push("session/prompt:test first");
            assert_eq!(
                &sim.history("home", Record::AcpRequests(agent))?[initial..],
                expected
            );
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E26"]
async fn switch_in_place() -> Result {
    for agent in AGENTS {
        for surface in ["status bar", "composer", "cli"] {
            let mut sim = support::fleet(&[]).await?;
            for login in ["a", "b", "system"] {
                sim.act("home", Action::ImportLogin("codex", login, "local"))?;
            }
            sim.act("home", Action::LaunchAgent(agent, "Auto"))?;
            sim.act("home", Action::Turn(agent, "history"))?;
            sim.act("home", Action::Draft(agent, "unsent"))?;
            let session = sim.history("home", Record::Session(agent))?;
            assert_ne!(session, [] as [String; 0]);
            for mode in ["Pinned:b", "Pinned:system", "Auto"] {
                sim.act("home", Action::SwitchLogin(agent, surface, mode))?;
                assert_eq!(sim.history("home", Record::LoginMode(agent))?, [mode]);
                assert_eq!(sim.history("home", Record::Session(agent))?, session);
                assert_eq!(
                    sim.history("home", Record::Conversation(agent))?,
                    ["history"]
                );
                assert_eq!(sim.history("home", Record::Draft(agent))?, ["unsent"]);
            }
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E27"]
async fn share_non_secret_state() -> Result {
    for (provider, allowed) in [
        (
            "codex",
            vec![
                "sessions/",
                "archived_sessions/",
                "AGENTS.md",
                "non-secret caches",
            ],
        ),
        ("claude", vec!["transcripts"]),
    ] {
        let mut sim = support::fleet(&[]).await?;
        for login in ["a", "b"] {
            sim.act("home", Action::ImportLogin(provider, login, "local"))?;
        }
        for &file in &allowed {
            sim.act("home", Action::LoginFixture("a", file, "public"))?;
        }
        for file in ["auth.json", "credentials", "secret cache"] {
            sim.act("home", Action::LoginFixture("a", file, "TOKEN_CANARY"))?;
        }
        sim.act("home", Action::LaunchAgent("interactive", "a"))?;
        sim.act(
            "home",
            Action::SwitchLogin("interactive", "cli", "Pinned:b"),
        )?;
        assert_eq!(sim.history("home", Record::SharedState("b"))?, allowed);
        for record in [Record::Logs, Record::Disclosures] {
            assert!(
                !sim.history("home", record)?
                    .join("")
                    .contains("TOKEN_CANARY")
            );
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E28"]
async fn require_confirmed_handoff() -> Result {
    for (from, to) in [
        ("antigravity", "antigravity"),
        ("codex", "claude"),
        ("claude", "antigravity"),
        ("antigravity", "codex"),
    ] {
        let mut sim = support::fleet(&[]).await?;
        sim.act("home", Action::ImportLogin(from, "a", "local"))?;
        sim.act("home", Action::ImportLogin(to, "b", "local"))?;
        sim.act("home", Action::LaunchAgent("crew", "a"))?;
        sim.act("home", Action::Turn("crew", "work"))?;
        sim.act("home", Action::Fault("delay checkpoint confirmation"))?;
        sim.act("home", Action::Checkpoint("crew"))?;
        sim.act("home", Action::SwitchLogin("crew", "cli", "Pinned:b"))?;
        assert_eq!(
            sim.history("home", Record::Resumes("crew"))?,
            [] as [String; 0]
        );
        assert_eq!(sim.history("home", Record::AgentBinding("crew"))?, ["a"]);
        sim.act("home", Action::Deliver("checkpoint confirmation"))?;
        sim.act("home", Action::SwitchLogin("crew", "cli", "Pinned:b"))?;
        assert_eq!(sim.history("home", Record::AgentBinding("crew"))?, ["b"]);
        assert_eq!(
            sim.history("home", Record::Resumes("crew"))?,
            sim.history("home", Record::LastConfirmed)?
        );
        assert_eq!(sim.history("home", Record::Resumes("crew"))?.len(), 1);
        assert_eq!(
            sim.history("home", Record::SharedState("b"))?,
            [] as [String; 0]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E29"]
async fn spread_owned_logins() -> Result {
    for provider in ["codex", "claude", "antigravity"] {
        let mut sim = support::fleet(&[]).await?;
        for account in ["a", "b"] {
            sim.act("home", Action::ImportLogin(provider, account, "local"))?;
        }
        sim.act("home", Action::ImportLogin(provider, "0", "other user"))?;
        assert_eq!(
            sim.history("home", Record::ProviderMode(provider))?,
            ["spread"]
        );
        let mut bindings = Vec::new();
        for agent in ["crew:1", "crew:2"] {
            sim.act("home", Action::LaunchAgent(agent, "default"))?;
            assert_eq!(sim.history("home", Record::LoginMode(agent))?, ["Auto"]);
            bindings.extend(sim.history("home", Record::AgentBinding(agent))?);
        }
        bindings.sort();
        assert_eq!(bindings, ["a", "b"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E30"]
async fn serialize_provider_accounts() -> Result {
    let mut sim = support::fleet(&[]).await?;
    for (provider, account) in [("antigravity", "a"), ("antigravity", "b"), ("codex", "c")] {
        sim.act("home", Action::ImportLogin(provider, account, "local"))?;
    }
    sim.act("home", Action::ProviderMode("antigravity", "one_active"))?;
    assert_eq!(
        sim.history("home", Record::ProviderMode("codex"))?,
        ["spread"]
    );
    for (agent, login) in [("global", "a"), ("crew", "b"), ("interactive", "c")] {
        sim.act("home", Action::LaunchAgent(agent, login))?;
    }
    assert_eq!(
        sim.history("home", Record::Running)?,
        ["global", "interactive"]
    );
    assert_eq!(sim.history("home", Record::Queue)?, ["crew"]);
    sim.act("home", Action::Finish("global"))?;
    assert_eq!(sim.history("home", Record::AgentBinding("crew"))?, ["b"]);
    assert_eq!(sim.history("home", Record::Queue)?, [] as [String; 0]);

    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E31"]
async fn import_local_only() -> Result {
    for provider in ["codex", "claude", "antigravity"] {
        let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
        sim.act("left", Action::LoginFixture("a", "token", "LOCAL_CANARY"))?;
        for _ in 0..2 {
            sim.act("left", Action::ImportLogin(provider, "a", "local"))?;
        }
        sim.sync("left").await?;
        sim.sync("right").await?;
        assert_eq!(sim.history("home", Record::Accounts)?, ["a"]);
        assert_eq!(sim.history("left", Record::LiveTokens("a"))?.len(), 1);
        for peer in ["home", "right"] {
            assert_eq!(
                sim.history(peer, Record::LiveTokens("a"))?,
                [] as [String; 0]
            );
            for record in [Record::Logs, Record::Disclosures] {
                assert!(!sim.history(peer, record)?.join("").contains("LOCAL_CANARY"));
            }
        }
    }
    Ok(())
}

async fn portable() -> std::result::Result<orbist_sim::Sim, Box<dyn std::error::Error>> {
    let mut sim = support::fleet(&[("left", Role::Worker), ("right", Role::Worker)]).await?;
    sim.act("home", Action::ImportLogin("codex", "a", "rotating OAuth"))?;
    for peer in ["left", "right"] {
        sim.act("home", Action::Grant(peer, "account:a"))?;
    }
    assert_eq!(sim.history("home", Record::LeaseHolder("a"))?, ["home:1"]);
    Ok(sim)
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E32"]
async fn fence_previous_holder() -> Result {
    let mut sim = portable().await?;
    sim.act("home", Action::TransferLease("a", "left", 1))?;
    sim.act("home", Action::RefreshLogin("a", 1))?;
    sim.act("home", Action::TransferLease("a", "right", 1))?;
    assert_eq!(
        sim.history("home", Record::Refusals)?,
        ["stale epoch", "stale epoch"]
    );
    assert_eq!(sim.history("home", Record::LeaseHolder("a"))?, ["left:2"]);
    assert_eq!(
        sim.history("home", Record::LiveTokens("a"))?,
        [] as [String; 0]
    );
    assert_eq!(
        sim.history("right", Record::LiveTokens("a"))?,
        [] as [String; 0]
    );
    sim.act("left", Action::RefreshLogin("a", 2))?;
    assert_eq!(sim.history("left", Record::LiveTokens("a"))?.len(), 1);
    assert_eq!(sim.history("left", Record::Refusals)?, [] as [String; 0]);

    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E33"]
async fn refuse_busy_lease() -> Result {
    for busy in ["execution", "refresh"] {
        let mut sim = portable().await?;
        if busy == "execution" {
            sim.act("home", Action::LaunchAgent("crew", "a"))?;
        } else {
            sim.act("home", Action::Fault("delay refresh response"))?;
            sim.act("home", Action::RefreshLogin("a", 1))?;
        }
        sim.act("home", Action::TransferLease("a", "left", 1))?;
        assert_eq!(sim.history("home", Record::Refusals)?, ["busy"]);
        assert_eq!(sim.history("home", Record::LeaseHolder("a"))?, ["home:1"]);
        assert_eq!(sim.history("home", Record::LiveTokens("a"))?.len(), 1);
        assert_eq!(
            sim.history("left", Record::LiveTokens("a"))?,
            [] as [String; 0]
        );
        if busy == "execution" {
            sim.act("home", Action::Finish("crew"))?;
        } else {
            sim.act("home", Action::Deliver("refresh response"))?;
        }
        sim.act("home", Action::TransferLease("a", "left", 1))?;
        assert_eq!(sim.history("home", Record::LeaseHolder("a"))?, ["left:2"]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E34"]
async fn race_idle_transfers() -> Result {
    for (first, second) in [("left", "right"), ("right", "left")] {
        let mut sim = portable().await?;
        sim.act("home", Action::RaceLease("a", first, second))?;
        let holder = sim.history("home", Record::LeaseHolder("a"))?;
        assert_eq!(holder.len(), 1);
        assert!(matches!(holder[0].as_str(), "left:2" | "right:2"));
        sim.kill("home");
        sim.restart("home");
        sim.act("home", Action::TransferLease("a", second, 1))?;
        assert_eq!(sim.history("home", Record::LeaseHolder("a"))?, holder);
        for peer in ["home", "left", "right"] {
            assert_eq!(
                sim.history(peer, Record::LiveTokens("a"))?.len(),
                usize::from(holder[0] == format!("{peer}:2"))
            );
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E35"]
async fn deny_revoked_lease() -> Result {
    let mut sim = portable().await?;
    sim.partition("home", "left");
    sim.act("home", Action::Revoke("left"))?;
    sim.heal("home", "left");
    sim.act("home", Action::TransferLease("a", "left", 1))?;
    sim.act("left", Action::RefreshLogin("a", 1))?;
    assert_eq!(sim.history("home", Record::LeaseHolder("a"))?, ["home:1"]);
    assert_eq!(
        sim.history("left", Record::LiveTokens("a"))?,
        [] as [String; 0]
    );
    assert_eq!(sim.history("left", Record::Disclosures)?, [] as [String; 0]);
    assert_ne!(sim.history("left", Record::Refusals)?, [] as [String; 0]);

    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E36"]
async fn keep_bound_on_origin() -> Result {
    for kind in ["system", "OS-keychain-only", "enterprise-bound"] {
        let mut sim = support::fleet(&[("origin", Role::Worker), ("other", Role::Worker)]).await?;
        sim.act("origin", Action::ImportLogin("claude", kind, kind))?;
        let requirement = format!("account:{kind}");
        sim.act("home", Action::Grant("other", &requirement))?;
        sim.act("home", Action::TransferLease(kind, "other", 1))?;
        assert_eq!(sim.history("home", Record::Refusals)?, ["device bound"]);
        sim.act("home", Action::Require("task", &requirement))?;
        sim.act("home", Action::Launch("task"))?;
        assert_eq!(sim.history("home", Record::Owner("task"))?, ["origin"]);
        assert_eq!(
            sim.history("other", Record::LiveTokens(kind))?,
            [] as [String; 0]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "pending N03-E37"]
async fn reject_unavailable_pin() -> Result {
    for mode in ["Pinned:system", "Pinned:missing"] {
        let mut sim = support::fleet(&[]).await?;
        sim.act("home", Action::ImportLogin("codex", "a", "local"))?;
        sim.act("home", Action::LaunchAgent("interactive", "a"))?;
        sim.act("home", Action::Draft("interactive", "unsent"))?;
        sim.act("home", Action::SwitchLogin("interactive", "cli", mode))?;
        assert_eq!(
            sim.history("home", Record::AgentBinding("interactive"))?,
            ["a"]
        );
        assert_eq!(
            sim.history("home", Record::Draft("interactive"))?,
            ["unsent"]
        );
        assert_eq!(sim.history("home", Record::Launches)?, ["interactive"]);
        assert_ne!(sim.history("home", Record::Refusals)?, [] as [String; 0]);
    }
    Ok(())
}
