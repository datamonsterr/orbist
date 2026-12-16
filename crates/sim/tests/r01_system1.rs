#[path = "support/home.rs"]
mod home;
#[path = "support/optimization.rs"]
mod optimization;
#[path = "support/rank.rs"]
mod rank;
#[allow(unused_imports)]
use optimization::*;
use orbist_engine::{
    desktop::Journal,
    execution::{
        self, Programs,
        spill::{self, Owner, Spills},
        system1,
    },
};
use orbist_system1::{Config, Output, Overrides, SpillStore};

#[test]
fn run_native_without_helpers() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let empty = tempfile::tempdir()?;
    let programs = Programs::confined(empty.path(), empty.path());
    for name in ["so", "otherskill", "tokimi"] {
        assert!(programs.resolve(name).is_none());
    }
    let mut worker = home::home(dir.path(), "worker")?;
    let cwd = std::env::current_dir()?;
    let scope = project(&mut worker, &cwd)?;
    let mut limits = Config::default().limits;
    limits.schema_bytes = 1;
    limits.output_bytes = 128;
    enable(
        dir.path(),
        &mut worker,
        &scope,
        &Overrides {
            standalone: Some(true),
            skills: Some(true),
            prune: Some(true),
            terse: Some(true),
            compress: Some(true),
            limits: Some(limits),
            ..Overrides::default()
        },
    )?;
    system1::index(dir.path(), &scope, &bank())?;
    let config = system1::read(&Journal(&mut worker), &scope)?.effective;
    let placed =
        orbist_routing::select_machine(&rank::task(), &[("worker", rank::worker())].into());
    assert_eq!(placed, Ok("worker"));
    let prompt = execution::system1_context(
        &config,
        system1::bank(dir.path(), &scope).as_ref(),
        "rust review",
        "",
    );
    assert!(prompt.contains("Run rust tests"));
    assert!(prompt.contains(orbist_system1::preset(true)));
    assert_eq!(hook(&mut worker, dir.path())?, prompt);
    #[cfg(unix)]
    {
        let (args, _) = spawning(&mut worker, dir.path(), &scope, "native")?;
        assert!(args.join(" ").contains(&prompt));
        assert!(args.join(" ").contains("mcp-proxy"));
    }
    assert_eq!(proxy(&mut worker, dir.path(), &cwd)?, ["system1_requery"]);
    let output = Output {
        stdout: "work\n".repeat(500).into_bytes(),
        stderr: b"warning: dirty".to_vec(),
        exit: Some(1),
    };
    let owner = Owner {
        user: "me".into(),
        machine: "worker".into(),
        project: "1".into(),
        session: "s".into(),
        operation: "op".into(),
        revision: 1,
    };
    let mut spills = Spills::new(dir.path(), [8; 32], owner, 1, 20, 1 << 20);
    let (reduced, handle) = spill::compact(&mut spills, &output, config.limits.output_bytes, None);
    assert!(reduced.stdout.len() < output.stdout.len());
    assert_eq!(reduced.stderr, output.stderr);
    let h = handle.ok_or_else(|| anyhow::anyhow!("missing original"))?;
    assert!(spills.read(&h, 0, 128).is_ok());
    Ok(())
}

#[cfg(unix)]
#[test]
fn resolve_only_native_drivers() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut worker = home::home(dir.path(), "worker")?;
    let cwd = std::env::current_dir()?;
    let scope = project(&mut worker, &cwd)?;
    enable(
        dir.path(),
        &mut worker,
        &scope,
        &Overrides {
            standalone: Some(true),
            ..Overrides::default()
        },
    )?;
    let (_, spawned) = spawning(&mut worker, dir.path(), &scope, "native")?;
    assert!(
        spawned.iter().any(|name| name == "claude"),
        "the resolver must have seen the native driver: {spawned:?}"
    );
    for helper in ["so", "otherskill", "tokimi"] {
        assert!(
            spawned.iter().all(|name| name != helper),
            "{helper} was resolved for a spawn: {spawned:?}"
        );
    }
    assert!(
        spawned
            .iter()
            .all(|name| matches!(name.as_str(), "claude" | "codex" | "agy" | "pi")),
        "{spawned:?}"
    );
    Ok(())
}
