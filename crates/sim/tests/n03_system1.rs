#[path = "support/home.rs"]
mod home;
#[path = "support/optimization.rs"]
mod optimization;
#[allow(clippy::unwrap_used)]
#[path = "../../engine/tests/system1/mod.rs"]
mod provider_fixture;
mod support;

use optimization::*;
use orbist_engine::{
    desktop::Journal,
    execution::{self, Harness, Opening, system1},
};
use orbist_fleet::{Applied, Coordinator};
use orbist_protocol::{LocalReply, LocalRequest, Role};
use orbist_system1::*;
use serde_json::json;

struct Codex {
    sent: Vec<serde_json::Value>,
    replies: std::vec::IntoIter<serde_json::Value>,
}
impl execution::Wire for Codex {
    fn send(&mut self, message: &serde_json::Value) -> std::io::Result<()> {
        self.sent.push(message.clone());
        Ok(())
    }
    fn receive(&mut self) -> std::io::Result<Option<serde_json::Value>> {
        Ok(self.replies.next())
    }
}

fn computer(machine: &str) -> Scope {
    Scope::Computer {
        machine: machine.into(),
    }
}
fn edit(home: &mut Coordinator, revision: u64, overrides: Overrides) -> anyhow::Result<Applied> {
    let scope = computer("node-a");
    let request = LocalRequest::EditSystem1 {
        scope: scope.clone(),
        revision,
        computer_revision: revision,
        overrides: Overrides {
            enabled: Some(true),
            ..overrides
        },
    };
    assert!(matches!(
        orbist_headless::system1::settings(home, std::path::Path::new("."), &request),
        LocalReply::System1(_)
    ));
    execution::pending_setting(&Journal(home), &system1::name(&scope))?
        .ok_or_else(|| anyhow::anyhow!("missing revision"))
}
fn install(
    data: &std::path::Path,
    worker: &mut Coordinator,
    receipt: &Applied,
) -> anyhow::Result<bool> {
    let peer = worker.identity().clone();
    Ok(system1::install(
        &mut Journal(worker),
        &peer,
        &computer("node-a"),
        receipt,
        data,
    )?)
}
#[tokio::test(start_paused = true)]
async fn share_one_revision() -> anyhow::Result<()> {
    let mut fleet = support::fleet(&[("a", Role::Worker), ("b", Role::Worker)]).await?;
    let dir = tempfile::tempdir()?;
    let mut a = home::home(dir.path(), "a")?;
    let mut b = home::home(dir.path(), "b")?;
    let scope = project(&mut a, &std::env::current_dir()?)?;
    system1::index(dir.path(), &scope, &bank())?;
    let receipt = edit(
        fleet.coordinator(),
        0,
        Overrides {
            skills: Some(true),
            terse: Some(true),
            standalone: Some(true),
            ..Overrides::default()
        },
    )?;
    assert!(install(dir.path(), &mut b, &receipt).is_err());
    assert!(install(dir.path(), &mut a, &receipt).is_err());
    assert_eq!(
        system1::read(&Journal(&mut a), &scope)?.computer_revision,
        0
    );
    token::provision(dir.path())?;
    assert!(install(dir.path(), &mut a, &receipt)?);
    execution::acknowledge_setting(&mut Journal(fleet.coordinator()), &receipt)?;
    let snapshot = system1::read(&Journal(&mut a), &scope)?;
    assert_eq!(snapshot.computer_revision, receipt.revision);
    let context = execution::system1_context(
        &snapshot.effective,
        system1::bank(dir.path(), &scope).as_ref(),
        "rust review",
        "",
    );
    let cwd = std::env::current_dir()?;
    let mut opening = Opening::in_directory(&cwd);
    opening.instructions = Some(&context);
    let acp = opening.acp_params();
    let mut codex = Codex {
        sent: vec![],
        replies: vec![
            json!({"id":1,"result":{}}),
            json!({"id":2,"result":{"thread":{"id":"thread"}}}),
            json!({"id":3,"result":{}}),
            json!({"method":"turn/completed","params":{"turn":{"status":"completed"}}}),
        ]
        .into_iter(),
    };
    execution::converse(Harness::Codex, &mut codex, &opening, "rust review")?;
    let launch = execution::native_launch(Harness::Claude, &cwd)
        .ok_or_else(|| anyhow::anyhow!("missing Claude"))?
        .instructed(Harness::Claude, &context);
    for prompt in [
        launch.arguments.join(" "),
        codex.sent[2]["params"]["developerInstructions"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        acp["_meta"]["antigravity"]["systemPrompt"]["append"]
            .as_str()
            .unwrap_or_default()
            .into(),
        hook(&mut a, dir.path())?,
    ] {
        assert_eq!(prompt.matches("Run rust tests").count(), 1);
        assert_eq!(prompt.matches(preset(true)).count(), 1);
        assert!(!prompt.contains("python"));
    }
    #[cfg(unix)]
    {
        let args = managed(&mut a, dir.path(), &scope, "managed-a")?.join(" ");
        assert_eq!(args.matches("Run rust tests").count(), 1);
        assert_eq!(args.matches(preset(true)).count(), 1);
        let other_data = tempfile::tempdir()?;
        let other_scope = project(&mut b, &cwd)?;
        system1::index(other_data.path(), &other_scope, &bank())?;
        let args = managed(&mut b, other_data.path(), &other_scope, "managed-b")?.join(" ");
        assert!(!args.contains("Run rust tests"));
        assert!(!args.contains(preset(true)));
    }
    let other = system1::read(&Journal(&mut b), &computer("b"))?;
    assert_eq!(other.revision, 0);
    assert_eq!(
        execution::system1_context(&other.effective, Some(&bank()), "rust review", ""),
        ""
    );
    Ok(())
}

#[test]
fn isolate_project_override() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut worker = home::home(dir.path(), "worker")?;
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let first = project(&mut worker, a.path())?;
    let second = project(&mut worker, b.path())?;
    let mut limits = Config::default().limits;
    limits.schema_bytes = 1;
    enable(
        dir.path(),
        &mut worker,
        &computer("worker"),
        &Overrides {
            prune: Some(true),
            standalone: Some(true),
            limits: Some(limits),
            ..Overrides::default()
        },
    )?;
    for prune in [Some(false), None] {
        enable(
            dir.path(),
            &mut worker,
            &first,
            &Overrides {
                prune,
                ..Overrides::default()
            },
        )?;
        for (folder, scope, expected) in [
            (a.path(), &first, prune.is_none()),
            (b.path(), &second, true),
        ] {
            let config = system1::read(&Journal(&mut worker), scope)?.effective;
            assert_eq!(config.prune, expected);
            #[cfg(unix)]
            {
                let request = format!("review-{}-{expected}-{prune:?}", folder.display());
                let args = managed(&mut worker, dir.path(), scope, &request)?;
                assert_eq!(args.join(" ").contains("mcp-proxy"), expected);
            }
            let names = proxy(&mut worker, dir.path(), folder)?;
            assert!(names.iter().any(|s| s == "system1_requery"));
            assert_eq!(names.iter().any(|s| s == "extra"), !expected);
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn reconcile_offline_settings() -> anyhow::Result<()> {
    let mut fleet = support::fleet(&[("a", Role::Worker)]).await?;
    let dir = tempfile::tempdir()?;
    token::provision(dir.path())?;
    let mut worker = home::home(dir.path(), "a")?;
    let first = edit(
        fleet.coordinator(),
        0,
        Overrides {
            terse: Some(true),
            ..Overrides::default()
        },
    )?;
    install(dir.path(), &mut worker, &first)?;
    execution::acknowledge_setting(&mut Journal(fleet.coordinator()), &first)?;
    fleet.partition("home", "a");
    assert!(fleet.sync("a").await.is_err());
    let mut last = first.clone();
    for (revision, target) in [(1, Target::CloudflareClef), (2, Target::OpenRouterJev)] {
        last = edit(
            fleet.coordinator(),
            revision,
            Overrides {
                chain: Some(vec![target, Target::CheapestSlotted]),
                ..Overrides::default()
            },
        )?;
    }
    execution::acknowledge_setting(&mut Journal(fleet.coordinator()), &first)?;
    let state = system1::read(&Journal(fleet.coordinator()), &computer("node-a"))?;
    assert_eq!((state.revision, state.applied_revision), (3, 1));
    let local = system1::read(&Journal(&mut worker), &computer("a"))?;
    assert_eq!(
        execution::system1_context(&local.effective, None, "test", ""),
        preset(true)
    );
    let mut provider = provider_fixture::rig(orbist_policy::Permission::Allow);
    provider.scope.peer = fleet.peer("a")?.clone();
    provider.config = local.effective;
    let ask = |fleet: &orbist_sim::Sim, provider: &mut provider_fixture::Rig| {
        use orbist_engine::execution::Authority;
        provider
            .home
            .1
            .set(fleet.confirms(&provider.scope.peer).is_err());
        let (answer, calls) = provider.run(
            &provider_fixture::choice(),
            vec![Ok(json!({"answer":{"choice":"a"}}))],
            false,
        );
        (answer, calls.len())
    };
    assert_eq!(ask(&fleet, &mut provider), (None, 0));
    fleet.heal("home", "a");
    fleet.sync("a").await?;
    assert!(install(dir.path(), &mut worker, &last)?);
    assert!(!install(dir.path(), &mut worker, &last)?);
    assert!(install(dir.path(), &mut worker, &first).is_err());
    execution::acknowledge_setting(&mut Journal(fleet.coordinator()), &last)?;
    let current = system1::read(&Journal(&mut worker), &computer("a"))?.effective;
    provider.config = current.clone();
    assert_eq!(
        ask(&fleet, &mut provider),
        (Some(Answer::Choice("a".into())), 1)
    );
    assert_eq!(
        current.chain,
        [Target::OpenRouterJev, Target::CheapestSlotted]
    );
    Ok(())
}
