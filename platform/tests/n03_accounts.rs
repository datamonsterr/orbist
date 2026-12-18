use std::{
    env, fs,
    path::{Path, PathBuf},
    thread,
};

use orbist_engine::execution::{
    AgentError, AgentSession, Harness, Keyring, LeaseError, Opening, Process, Programs, ToolServer,
    Toolset, Vault, agent_launches, begin_refresh, converse, finish_refresh, held_agents,
    import_login, keep_session, launch_agent, native_launch, pi_launch, prepare_pi_home,
    provider_mode, record_login, set_provider_mode, set_toolset, share_state, switch_login,
    transfer_lease,
};
use orbist_store::Store;
use secrecy::SecretString;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn live() -> Option<PathBuf> {
    env::var_os("ORBIST_ACCOUNT_FIXTURE")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn programs(root: &Path) -> Programs {
    orbist_fleet::checkpoint::checkout::configure(
        env::temp_dir().join(format!("orbist-account-leases-{}", std::process::id())),
    );
    Programs::confined(root.join("bin"), root)
}

fn concurrent(
    harness: Harness,
    provider: &'static str,
    private: &'static str,
    shared: Option<&str>,
) -> Result {
    let temp = tempfile::tempdir()?;
    let roots = [temp.path().join("a"), temp.path().join("b")];
    for (i, root) in roots.iter().enumerate() {
        fs::create_dir_all(root)?;
        fs::write(root.join(private), i.to_string())?;
    }
    if let Some(name) = shared {
        fs::create_dir(roots[0].join(name))?;
        fs::write(roots[0].join(name).join("thread"), "session")?;
        share_state(harness, &roots[0], &roots[1])?;
        assert_eq!(
            fs::read_to_string(roots[1].join(name).join("thread"))?,
            "session"
        );
    }
    if let Some(fixture) = live() {
        let homes = fixture.join(provider);
        let left = homes.join("0").canonicalize()?;
        let right = homes.join("1").canonicalize()?;
        assert_ne!(left, right);
        if left.join(private).exists() || right.join(private).exists() {
            assert!(fs::read(left.join(private))? != fs::read(right.join(private))?);
        }
    }
    let handles = roots
        .into_iter()
        .enumerate()
        .map(|(i, root)| {
            thread::spawn(move || -> Result<Option<String>> {
                let fixture = live();
                let home = fixture
                    .as_ref()
                    .map_or_else(|| root.clone(), |f| f.join(provider).join(i.to_string()));
                let mut session: Option<String> = None;
                for _ in 0..2 {
                    let mut launch =
                        native_launch(harness, &home).ok_or("native driver missing")?;
                    assert!(launch.secret.is_none());
                    assert!(launch.is_managed());
                    if harness == Harness::Antigravity {
                        assert_eq!(
                            launch.arguments,
                            [
                                "acp",
                                "--gemini_dir",
                                &home.join(".gemini").display().to_string(),
                                "--dangerously-skip-permissions",
                            ]
                        );
                        assert_eq!(
                            launch.environment,
                            [("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1".into())]
                        );
                    } else {
                        let key = if harness == Harness::Codex {
                            "CODEX_HOME"
                        } else {
                            "CLAUDE_CONFIG_DIR"
                        };
                        assert_eq!(launch.environment, [(key, home.display().to_string())]);
                    }
                    if let Some(f) = &fixture {
                        let mut opening = Opening::in_directory(f);
                        if let Some(id) = session.as_deref() {
                            launch = launch.resuming(harness, id);
                            opening.resume = Some(id);
                        }
                        let mut process = Process::spawn(
                            &launch,
                            &programs(f),
                            f,
                            &format!("{provider}-{i}"),
                            std::sync::Arc::default(),
                        )?;
                        let turn = converse(harness, &mut process, &opening, "Reply with OK")?;
                        assert_ne!(turn.reply, "");
                        if harness != Harness::Antigravity
                            && let Some(id) = &session
                        {
                            assert_eq!(id, &turn.session);
                        }
                        session = Some(turn.session);
                    }
                    assert_eq!(fs::read_to_string(root.join(private))?, i.to_string());
                }
                Ok(session)
            })
        })
        .collect::<Vec<_>>();
    let sessions = handles
        .into_iter()
        .map(|h| h.join().map_err(|_| "native thread failed")?)
        .collect::<Result<Vec<_>>>()?;
    if sessions[0].is_some() {
        assert_ne!(sessions[0], sessions[1]);
    }
    Ok(())
}

#[test]
fn concurrent_codex() -> Result {
    concurrent(Harness::Codex, "codex", "auth.json", Some("sessions"))
}

#[test]
fn concurrent_claude() -> Result {
    concurrent(
        Harness::Claude,
        "claude",
        ".credentials.json",
        Some("projects"),
    )?;
    let temp = tempfile::tempdir()?;
    let mut store = Store::open(&temp.path().join("journal"))?;
    for name in ["left", "right"] {
        record_login(&mut store, name, "claude")?;
    }
    keep_session(
        &mut store,
        "mate",
        &AgentSession {
            account: "left".into(),
            session: "transcript".into(),
            ..AgentSession::default()
        },
    )?;
    for mode in ["Pinned:right", "Pinned:left"] {
        assert_eq!(
            switch_login(&mut store, "mate", mode)?.session,
            "transcript"
        );
    }
    Ok(())
}

#[test]
fn concurrent_antigravity() -> Result {
    concurrent(Harness::Antigravity, "agy", "credentials", None)
}

#[test]
fn stock_acp_roles() -> Result {
    let temp = tempfile::tempdir()?;
    let mut store = Store::open(&temp.path().join("journal"))?;
    record_login(&mut store, "private", "antigravity")?;
    for role in ["global", "project", "crew"] {
        let mut tools = Toolset::default();
        tools.limit -= 1;
        set_toolset(&mut store, role, &tools)?;
        assert!(matches!(
            launch_agent(&mut store, temp.path(), role, "private"),
            Err(AgentError::OverBudget { .. })
        ));
        assert!(held_agents(&store)?.contains(&role.to_owned()));
        assert!(!agent_launches(&store)?.iter().any(|a| a.agent == role));
        set_toolset(&mut store, role, &Toolset::default())?;
        let launch = launch_agent(&mut store, temp.path(), role, "private")?;
        assert_eq!(launch.tools, Toolset::default().tools);
        if let Some(root) = live() {
            let plan =
                native_launch(Harness::Antigravity, &root.join("agy/0")).ok_or("missing agy")?;
            let log = temp.path().join(role);
            let server = ToolServer {
                program: root
                    .join("bin")
                    .join(format!("record-mcp{}", env::consts::EXE_SUFFIX))
                    .display()
                    .to_string(),
                arguments: vec![log.display().to_string()],
            };
            let servers = [server.acp()];
            let mut opening = Opening::in_directory(&root);
            opening.instructions = Some(role);
            opening.servers = &servers;
            opening.concurrent = role != "crew";
            let steer = std::cell::Cell::new(Some("Continue and report the result".to_string()));
            let next = || steer.take();
            opening.steering = Some(&next);
            let mut process = Process::spawn(
                &plan,
                &programs(&root),
                &root,
                role,
                std::sync::Arc::default(),
            )?;
            let turn = converse(
                Harness::Antigravity,
                &mut process,
                &opening,
                "Call the Orbist task_status tool and report its answer",
            )?;
            assert!(steer.take().is_none());
            assert_ne!(turn.reply, "");
            assert!(fs::read_to_string(log)?.contains("tools/call"));
        }
    }
    Ok(())
}

#[test]
fn native_pi_matrix() -> Result {
    let temp = tempfile::tempdir()?;
    let endpoint =
        env::var("ORBIST_PI_ENDPOINT").unwrap_or_else(|_| "https://example.org/v1".into());
    for (provider, id, var) in [
        ("Grok", "xai", "XAI_API_KEY"),
        ("Kimi Code", "kimi-coding", "KIMI_API_KEY"),
        ("Copilot", "github-copilot", "COPILOT_GITHUB_TOKEN"),
        ("OpenCode Go", "opencode-go", "OPENCODE_API_KEY"),
        ("OpenRouter", "openrouter", "OPENROUTER_API_KEY"),
        (
            "Amazon Bedrock",
            "amazon-bedrock",
            "AWS_BEARER_TOKEN_BEDROCK",
        ),
        (endpoint.as_str(), "custom", "ORBIST_PI_API_KEY"),
    ] {
        let home = temp.path().join(id);
        fs::create_dir(&home)?;
        let key = if live().is_some() {
            env::var(var)?
        } else {
            "PI_KEY_CANARY".into()
        };
        let plan = pi_launch(provider, &home, Some(SecretString::from(key.clone())));
        assert_eq!(plan.arguments, ["--mode", "rpc", "--provider", id]);
        assert_eq!(plan.secret.as_ref().map(|(name, _)| *name), Some(var));
        assert!(!format!("{plan:?}").contains(&key));
        if let Some(root) = live() {
            prepare_pi_home(provider, &env::var("ORBIST_PI_MODEL")?, &home)?;
            let mut process = Process::spawn(
                &plan,
                &programs(&root),
                &root,
                id,
                std::sync::Arc::default(),
            )?;
            let turn = converse(
                Harness::Pi,
                &mut process,
                &Opening::in_directory(&root),
                "Reply with OK",
            )?;
            assert!(!turn.reply.is_empty() && !turn.reply.contains(&key));
        }
    }
    Ok(())
}

#[test]
fn interrupt_token_move() -> Result {
    for committed in [false, true] {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("journal");
        let mut store = Store::open(&file)?;
        let lease = import_login(&mut store, "user", "codex", "left", "managed")?;
        if committed {
            transfer_lease(&mut store, "user", "right", lease.epoch)?;
        }
        drop(store);
        let mut recovered = Store::open(&file)?;
        for (device, epoch, valid) in [("left", 1, !committed), ("right", 2, committed)] {
            let refresh = begin_refresh(&mut recovered, "user", device, epoch);
            if valid {
                let attempt = refresh?;
                if env::var("ORBIST_KEYRING").as_deref() == Ok("1") {
                    let key = format!("orbist-test-{}-{device}", std::process::id());
                    Keyring.store(&key, &SecretString::from("rotated"))?;
                    let found = Keyring.load(&key)?;
                    Keyring.remove(&key)?;
                    assert!(found.is_some());
                }
                finish_refresh(&mut recovered, &attempt)?;
            } else {
                assert!(matches!(refresh, Err(LeaseError::Stale)));
            }
        }
    }
    Ok(())
}

fn desktop(scenario: &str) -> Result {
    if env::var_os("ORBIST_UI_SESSION").is_some_and(|s| !s.is_empty()) {
        let status = std::process::Command::new(if cfg!(windows) { "python" } else { "python3" })
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../platform/tests/desktop.py"
            ))
            .arg(scenario)
            .status()?;
        assert!(status.success());
    }
    Ok(())
}

#[test]
fn open_meter_switcher() -> Result {
    let temp = tempfile::tempdir()?;
    let mut store = Store::open(&temp.path().join("journal"))?;
    for name in ["managed", "system"] {
        record_login(&mut store, name, "codex")?;
    }
    keep_session(
        &mut store,
        "composer",
        &AgentSession {
            account: "managed".into(),
            draft: "unsent draft".into(),
            session: "active".into(),
            ..AgentSession::default()
        },
    )?;
    for mode in ["system", "Pinned:managed", "Auto"] {
        let result = switch_login(&mut store, "composer", mode)?;
        assert_eq!(result.mode, mode);
        assert_eq!(result.draft, "unsent draft");
        assert_eq!(result.session, "active");
    }
    desktop("open_meter_switcher")
}

#[test]
fn inspect_provider_controls() -> Result {
    let temp = tempfile::tempdir()?;
    let mut store = Store::open(&temp.path().join("journal"))?;
    let login = import_login(&mut store, "managed", "codex", "home", "managed")?;
    assert_eq!(login.holder, "home");
    assert_eq!(provider_mode(&store, "codex")?, "spread");
    set_provider_mode(&mut store, "codex", "one_active")?;
    assert_eq!(provider_mode(&store, "codex")?, "one_active");
    assert_eq!(provider_mode(&store, "claude")?, "spread");
    record_login(&mut store, "second", "codex")?;
    launch_agent(&mut store, temp.path(), "one", "managed")?;
    assert!(matches!(
        launch_agent(&mut store, temp.path(), "two", "second"),
        Err(AgentError::Queued)
    ));
    set_provider_mode(&mut store, "codex", "spread")?;
    launch_agent(&mut store, temp.path(), "two", "second")?;
    desktop("inspect_provider_controls")
}

#[test]
fn inspect_acp_limits() -> Result {
    let temp = tempfile::tempdir()?;
    let mut store = Store::open(&temp.path().join("journal"))?;
    record_login(&mut store, "private", "antigravity")?;
    for scope in ["global", "project"] {
        let mut budget = Toolset::default();
        assert_eq!(budget.excess(), 0);
        budget.tools.push("extra".into());
        set_toolset(&mut store, scope, &budget)?;
        assert_eq!(budget.excess(), 1);
        assert!(
            matches!(launch_agent(&mut store,temp.path(),scope,"private"),
            Err(AgentError::OverBudget{tools,limit}) if tools==budget.tools.len() && limit==budget.limit)
        );
        assert!(held_agents(&store)?.contains(&scope.to_string()));
    }
    desktop("inspect_acp_limits")
}

#[test]
fn updater_accessibility() -> Result {
    use orbist_engine::execution::{
        Change, ReleaseChannel, UpdateState, Upgrade, dismiss_whats_new, update_state, whats_new,
    };
    use orbist_fleet::Durable;
    use orbist_store::{Record, Scope};

    let temp = tempfile::tempdir()?;
    let file = temp.path().join("journal");
    let mut store = Store::open(&file)?;
    let mut state = UpdateState::default();
    state.history.push(Upgrade {
        version: "v1.2.0".into(),
        channel: ReleaseChannel::Stable,
        notes_url: "https://example.org/orbist/docs/whats-new/".into(),
        changes: 1,
        highlights: vec![Change {
            id: "install".into(),
            title: "Signed release".into(),
            body: "Verify the archive before installing.".into(),
            docs_pages: vec!["docs/installation".into()],
        }],
    });
    store.record(&[orbist_store::Change::Put(Record {
        scope: Scope::Engine,
        key: "updates/machine/home".into(),
        updated_at: 0,
        value: serde_json::to_value(state)?,
    })])?;
    let card = whats_new(&store, "home", "default")?.ok_or("missing announcement")?;
    assert_eq!(card.version, "v1.2.0");
    assert_eq!(card.channel.name(), "stable");
    assert_eq!(card.changes, 1);
    assert_eq!(
        card.highlights[0].body,
        "Verify the archive before installing."
    );
    assert_eq!(
        card.docs_url(&card.highlights[0].docs_pages[0]),
        "https://example.org/orbist/docs/installation/"
    );
    dismiss_whats_new(&mut store, "home", "default")?;
    drop(store);
    let reopened = Store::open(&file)?;
    assert!(whats_new(&reopened, "home", "default")?.is_none());
    assert_eq!(
        update_state(&reopened, "home")?.history[0].version,
        card.version
    );
    desktop("updater")
}

#[test]
fn authorize_discovered_worker() -> Result {
    desktop("enroll")
}
