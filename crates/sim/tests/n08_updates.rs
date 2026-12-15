mod support;

use orbist_protocol::Role;
use orbist_sim::{
    Sim,
    journey::{Action, Record},
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

async fn installed(version: &str, channel: &str, owner: &str) -> Result<Sim> {
    let mut sim = support::fleet(&[("worker", Role::Worker), ("standby", Role::Standby)]).await?;
    for device in ["home", "worker", "standby"] {
        sim.act(device, Action::Installed(version, channel, owner))?;
    }
    Ok(sim)
}

async fn offered() -> Result<Sim> {
    let mut sim = installed("v1.9.0", "stable", "direct").await?;
    sim.act("home", Action::OfferUpdate("v1.10.0", "stable"))?;
    Ok(sim)
}

#[tokio::test(start_paused = true)]
async fn manual_install() -> Result {
    let mut sim = offered().await?;
    sim.act("home", Action::Updater("check now"))?;
    assert_eq!(
        sim.history("home", Record::UpdateStatus)?,
        ["available", "v1.10.0", "auto off"]
    );
    assert_eq!(sim.history("home", Record::OrbistVersion)?, ["v1.9.0"]);
    sim.act("home", Action::Updater("update now"))?;
    assert_eq!(
        sim.history("home", Record::UpdateEvents)?,
        [
            "idle",
            "checking",
            "available",
            "downloading",
            "verifying",
            "draining",
            "staged",
            "restarting",
            "healthy",
            "admitting"
        ]
    );
    assert_eq!(sim.history("home", Record::OrbistVersion)?, ["v1.10.0"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn automatic_consent() -> Result {
    let mut sim = offered().await?;
    sim.act("worker", Action::OfferUpdate("v1.10.0", "stable"))?;
    sim.act("home", Action::Updater("enable automatic installation"))?;
    sim.kill("home");
    sim.restart("home");
    for device in ["home", "worker"] {
        sim.act(device, Action::Updater("scheduled check"))?;
    }
    assert_eq!(sim.history("home", Record::OrbistVersion)?, ["v1.10.0"]);
    assert_eq!(sim.history("worker", Record::OrbistVersion)?, ["v1.9.0"]);
    sim.act("home", Action::Updater("disable automatic installation"))?;
    sim.act("home", Action::OfferUpdate("v1.11.0", "stable"))?;
    sim.act("home", Action::Updater("scheduled check"))?;
    assert_eq!(sim.history("home", Record::OrbistVersion)?, ["v1.10.0"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn compare_channels() -> Result {
    for (current, channel, selection, next, feed, expected) in [
        (
            "v1.9.0",
            "stable",
            "stable",
            "v2.0.0-alpha.1",
            "alpha",
            "v1.9.0",
        ),
        ("v1.9.0", "stable", "stable", "v1.9.0", "stable", "v1.9.0"),
        (
            "v1.9.0",
            "stable",
            "alpha",
            "v1.9.0-alpha.10",
            "alpha",
            "v1.9.0",
        ),
        (
            "v2.0.0-alpha.10",
            "alpha",
            "stable",
            "v1.10.0",
            "stable",
            "v2.0.0-alpha.10",
        ),
        (
            "v2.0.0-alpha.10",
            "alpha",
            "stable",
            "v2.0.0",
            "stable",
            "v2.0.0",
        ),
        (
            "v2.0.0-alpha.2",
            "alpha",
            "alpha",
            "v2.0.0-alpha.10",
            "alpha",
            "v2.0.0-alpha.10",
        ),
    ] {
        let mut sim = installed(current, channel, "direct").await?;
        sim.act("home", Action::Configure("update channel", selection))?;
        sim.act("home", Action::OfferUpdate(next, feed))?;
        sim.act("home", Action::Updater("update now"))?;
        assert_eq!(sim.history("home", Record::OrbistVersion)?, [expected]);
        if expected == current {
            assert!(
                !sim.history("home", Record::UpdateEvents)?
                    .iter()
                    .any(|e| e == "downloading")
            );
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn respect_install_owner() -> Result {
    for (owner, help) in [
        ("brew", "brew upgrade orbist"),
        (
            "winget:Orbist.Desktop",
            "winget upgrade --id Orbist.Desktop",
        ),
        ("unknown", "verify install owner"),
        ("ios", "App Store"),
        ("android", "Google Play"),
    ] {
        let mut sim = installed("v1.9.0", "stable", owner).await?;
        sim.act("home", Action::OfferUpdate("v1.10.0", "stable"))?;
        sim.act("home", Action::Updater("update now"))?;
        assert_eq!(sim.history("home", Record::UpdateStatus)?, [help]);
        assert_eq!(sim.history("home", Record::OrbistVersion)?, ["v1.9.0"]);
        assert!(
            !sim.history("home", Record::UpdateEvents)?
                .iter()
                .any(|e| e == "downloading")
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn verify_before_drain() -> Result {
    for fault in [
        "unknown schema",
        "unsigned metadata",
        "invalid platform signature",
        "wrong digest",
        "wrong OS",
        "wrong architecture",
        "duplicate target",
        "no artifact",
        "insufficient space",
        "incompatible records",
        "insecure release notes URL",
        "minimum v2.0.0",
    ] {
        let mut sim = offered().await?;
        sim.act("home", Action::Start("busy", "home"))?;
        sim.act("home", Action::UpdateFault(fault))?;
        sim.act("home", Action::Updater("enable automatic installation"))?;
        sim.act("home", Action::Updater("scheduled check"))?;
        assert_eq!(sim.history("home", Record::OrbistVersion)?, ["v1.9.0"]);
        assert_eq!(sim.history("home", Record::Running)?, ["busy"]);
        assert!(
            !sim.history("home", Record::UpdateEvents)?
                .iter()
                .any(|e| e == "draining")
        );
        let message = if fault == "minimum v2.0.0" {
            "guided migration"
        } else {
            fault
        };
        assert_eq!(sim.history("home", Record::UpdateStatus)?, [message]);
        assert_eq!(
            sim.history("home", Record::UpdateCard("default"))?,
            [] as [String; 0]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn drain_crew() -> Result {
    let mut sim = offered().await?;
    sim.act("home", Action::Start("build", "home"))?;
    sim.act("home", Action::Start("edit", "home"))?;
    sim.act("home", Action::Approve("publish", "once"))?;
    sim.act("home", Action::Release("deploy", "r1"))?;
    sim.act("home", Action::Updater("update now"))?;
    sim.act("home", Action::Start("late", "home"))?;
    assert_eq!(sim.history("home", Record::UpdateStatus)?, ["draining"]);
    assert_eq!(sim.history("home", Record::Running)?, ["build", "edit"]);
    sim.act("home", Action::Finish("build"))?;
    assert_eq!(sim.history("home", Record::OrbistVersion)?, ["v1.9.0"]);
    sim.act("home", Action::Checkpoint("edit"))?;
    sim.act("home", Action::Updater("continue"))?;
    assert_eq!(sim.history("home", Record::OrbistVersion)?, ["v1.10.0"]);
    assert_eq!(sim.history("home", Record::Resumes("edit"))?.len(), 1);
    assert_eq!(sim.history("home", Record::Completed)?, ["build"]);
    assert_eq!(sim.history("home", Record::Grants("publish"))?, ["once"]);
    assert_eq!(sim.history("home", Record::Effects)?, ["deploy:r1"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn defer_unsafe_swap() -> Result {
    for reason in ["timeout", "cancel", "uncertain effect", "lost quorum"] {
        let mut sim = offered().await?;
        sim.act("home", Action::Start("busy", "home"))?;
        sim.act("home", Action::Updater("update now"))?;
        assert_eq!(sim.history("home", Record::UpdateStatus)?, ["draining"]);
        match reason {
            "cancel" => sim.act("home", Action::Updater("cancel"))?,
            "lost quorum" => {
                sim.partition("home", "worker");
                sim.partition("home", "standby");
            }
            _ => sim.act("home", Action::UpdateFault(reason))?,
        }
        sim.act("home", Action::Updater("continue"))?;
        assert_eq!(
            sim.history("home", Record::UpdateStatus)?,
            ["deferred", reason]
        );
        assert_eq!(sim.history("home", Record::OrbistVersion)?, ["v1.9.0"]);
        assert!(
            !sim.history("home", Record::UpdateEvents)?
                .iter()
                .any(|e| e == "staged")
        );
        if reason == "cancel" {
            sim.act("home", Action::Start("next", "home"))?;
            assert!(
                sim.history("home", Record::Running)?
                    .iter()
                    .any(|task| task == "next")
            );
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn recover_interrupted_install() -> Result {
    for point in [
        "after staging",
        "after atomic swap",
        "during data migration",
        "before health confirmation",
    ] {
        let mut sim = offered().await?;
        sim.act("home", Action::Draft("global", "unpublished"))?;
        sim.act("home", Action::CrashAt(point))?;
        sim.act("home", Action::Updater("update now"))?;
        sim.kill("home");
        sim.restart("home");
        assert_eq!(sim.history("home", Record::OrbistVersion)?, ["v1.10.0"]);
        assert_eq!(
            sim.history("home", Record::Draft("global"))?,
            ["unpublished"]
        );
        assert_eq!(
            sim.history("home", Record::UpdateData)?,
            ["v1.10.0", "compatible"]
        );
        let events = sim.history("home", Record::UpdateEvents)?;
        assert_eq!(events.iter().filter(|e| *e == "staged").count(), 1);
        assert!(events.ends_with(&["healthy".to_owned(), "admitting".to_owned()]));
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn restore_backup() -> Result {
    for failure in ["restart failed", "health check failed", "migration failed"] {
        let mut sim = offered().await?;
        sim.act("home", Action::Draft("global", "work"))?;
        sim.act("home", Action::UpdateFault(failure))?;
        sim.act("home", Action::Updater("enable automatic installation"))?;
        sim.act("home", Action::Updater("scheduled check"))?;
        sim.kill("home");
        sim.restart("home");
        sim.act("home", Action::Updater("scheduled check"))?;
        assert_eq!(sim.history("home", Record::OrbistVersion)?, ["v1.9.0"]);
        assert_eq!(
            sim.history("home", Record::UpdateData)?,
            ["v1.9.0", "compatible"]
        );
        assert_eq!(sim.history("home", Record::Draft("global"))?, ["work"]);
        assert_eq!(
            sim.history("home", Record::UpdateStatus)?,
            ["rolled back", failure, "manual recovery"]
        );
        assert_eq!(
            sim.history("home", Record::UpdateEvents)?
                .iter()
                .filter(|e| *e == "restarting")
                .count(),
            1
        );
        assert_eq!(
            sim.history("home", Record::UpdateCard("default"))?,
            [] as [String; 0]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn fence_unsafe_reader() -> Result {
    let mut sim = offered().await?;
    sim.act(
        "home",
        Action::UpdateFault("backup missing after incompatible migration"),
    )?;
    sim.act("home", Action::UpdateFault("health check failed"))?;
    sim.act("home", Action::Updater("update now"))?;
    sim.kill("home");
    sim.restart("home");
    assert_eq!(
        sim.history("home", Record::UpdateData)?,
        ["v1.10.0", "unopened"]
    );
    assert_eq!(
        sim.history("home", Record::UpdateStatus)?,
        ["manual recovery", "missing backup"]
    );
    assert!(
        !sim.history("home", Record::UpdateEvents)?
            .iter()
            .any(|e| e == "admitting")
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn roll_authorized_fleet() -> Result {
    let mut sim = offered().await?;
    sim.act("home", Action::Updater("update fleet"))?;
    for device in ["home", "standby", "worker"] {
        assert_eq!(sim.history(device, Record::OrbistVersion)?, ["v1.10.0"]);
        assert!(
            sim.history(device, Record::UpdateEvents)?
                .iter()
                .any(|e| e == "verifying")
        );
    }
    assert_eq!(
        sim.history("home", Record::UpdateRollout)?,
        [
            "v1.10.0",
            "stable",
            "peak offline 1",
            "quorum retained",
            "authority home"
        ]
    );
    sim.act("home", Action::Start("task", "worker"))?;
    assert_eq!(sim.history("worker", Record::Running)?, ["task"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn refuse_fleet_proposal() -> Result {
    for fault in [
        "unauthorized coordinator",
        "worker permission revoked",
        "worker refused",
        "invalid local signature",
        "stale coordinator epoch",
    ] {
        let mut sim = offered().await?;
        sim.act("worker", Action::UpdateFault(fault))?;
        sim.act("home", Action::Updater("update fleet"))?;
        assert_eq!(sim.history("worker", Record::OrbistVersion)?, ["v1.9.0"]);
        assert_eq!(
            sim.history("home", Record::UpdateRollout)?,
            ["worker", fault, "manual upgrade"]
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn recheck_returning_worker() -> Result {
    for (version, channel, reason) in [
        ("v1.9.0", "stable", "older"),
        ("v1.11.0", "stable", "newer"),
        ("v1.10.0-alpha.1", "alpha", "channel mismatch"),
        ("v1.10.0", "stable", "stale attestation"),
        ("v1.10.0", "stable", "unauthenticated attestation"),
    ] {
        let mut sim = offered().await?;
        sim.partition("home", "worker");
        sim.act("home", Action::Updater("update now"))?;
        sim.act("worker", Action::Installed(version, channel, "direct"))?;
        if reason.ends_with("attestation") {
            sim.act("worker", Action::UpdateFault(reason))?;
        }
        sim.heal("home", "worker");
        sim.act("home", Action::Updater("recheck fleet"))?;
        sim.act("home", Action::Start("queued", "worker"))?;
        assert_eq!(sim.history("worker", Record::Running)?, [] as [String; 0]);
        assert_eq!(sim.history("worker", Record::OrbistVersion)?, [version]);
        assert_eq!(
            sim.history("home", Record::UpdateRollout)?,
            ["worker", reason]
        );
        if reason == "older" {
            sim.act("worker", Action::OfferUpdate("v1.10.0", "stable"))?;
            sim.act("worker", Action::Updater("update now"))?;
            sim.act("home", Action::Updater("recheck fleet"))?;
            sim.act("home", Action::Start("retry", "worker"))?;
            assert!(
                sim.history("worker", Record::Running)?
                    .iter()
                    .any(|task| task == "retry")
            );
        }
    }
    Ok(())
}

fn add_changes(sim: &mut Sim, ranked: bool) -> Result {
    sim.act(
        "home",
        Action::UpdateChange(
            "Resume crew",
            "Keep progress.",
            "docs/crew",
            ranked.then_some(2),
        ),
    )?;
    sim.act(
        "home",
        Action::UpdateChange(
            "Pair phones",
            "Pair securely.",
            "docs/pair",
            ranked.then_some(1),
        ),
    )?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn present_highlights() -> Result {
    let mut sim = offered().await?;
    add_changes(&mut sim, true)?;
    sim.act("home", Action::Updater("update now"))?;
    sim.act("home", Action::UpdateProfile("a", "open"))?;
    assert_eq!(
        sim.history("home", Record::UpdateCard("a"))?,
        [
            "v1.10.0",
            "stable",
            "Pair phones",
            "Pair securely.",
            "docs/pair",
            "Resume crew",
            "Keep progress.",
            "docs/crew",
            "What's New"
        ]
    );
    sim.act("home", Action::UpdateProfile("a", "open docs/pair"))?;
    sim.act("home", Action::UpdateProfile("a", "open full notes"))?;
    assert_eq!(
        sim.history("home", Record::UpdateOpens)?,
        [
            "https://datamonsterr.github.io/orbist/docs/pair/",
            "https://datamonsterr.github.io/orbist/docs/whats-new/"
        ]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn deduplicate_cards() -> Result {
    let mut sim = offered().await?;
    sim.act("home", Action::UpdateProfile("a", "open"))?;
    assert_eq!(
        sim.history("home", Record::UpdateCard("a"))?,
        [] as [String; 0]
    );
    sim.act("home", Action::Updater("update now"))?;
    for profile in ["a", "b"] {
        for _ in 0..2 {
            sim.act("home", Action::UpdateProfile(profile, "open"))?;
        }
        assert_ne!(
            sim.history("home", Record::UpdateCard(profile))?,
            [] as [String; 0]
        );
        sim.act("home", Action::UpdateProfile(profile, "dismiss"))?;
        sim.kill("home");
        sim.restart("home");
        sim.act("home", Action::UpdateProfile(profile, "open"))?;
        assert_eq!(
            sim.history("home", Record::UpdateCard(profile))?,
            [] as [String; 0]
        );
        assert_eq!(
            sim.history("home", Record::UpdateHistory(profile))?,
            ["v1.10.0"]
        );
    }
    sim.act("home", Action::OfferUpdate("v1.11.0", "stable"))?;
    sim.act("home", Action::Updater("update now"))?;
    sim.act("home", Action::UpdateProfile("a", "open"))?;
    assert_eq!(
        sim.history("home", Record::UpdateHistory("a"))?,
        ["v1.10.0", "v1.11.0"]
    );
    assert!(
        sim.history("home", Record::UpdateCard("a"))?
            .iter()
            .any(|field| field == "v1.11.0")
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn summarize_without_highlights() -> Result {
    let mut sim = offered().await?;
    add_changes(&mut sim, false)?;
    sim.act("home", Action::Updater("update now"))?;
    sim.act("home", Action::UpdateProfile("a", "open"))?;
    assert_eq!(
        sim.history("home", Record::UpdateCard("a"))?,
        ["v1.10.0", "stable", "2 changes", "What's New"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn measure_fleet_outage() -> Result {
    let mut sim = offered().await?;
    sim.act("worker", Action::UpdateFault("peer drops during restart"))?;
    sim.act("home", Action::Updater("update fleet"))?;
    assert_eq!(
        sim.history("home", Record::UpdateRollout)?,
        [
            "v1.10.0",
            "stable",
            "peak offline 2",
            "quorum lost",
            "authority home"
        ]
    );
    Ok(())
}

async fn interrupted_rollout() -> Result<Sim> {
    let mut sim = offered().await?;
    sim.act("worker", Action::CrashAt("during data migration"))?;
    sim.act("home", Action::Updater("update fleet"))?;
    assert_eq!(
        sim.history("home", Record::UpdateRollout)?,
        ["worker", "update incomplete", "manual upgrade"]
    );
    assert_eq!(sim.history("worker", Record::OrbistVersion)?, ["v1.9.0"]);
    for device in ["home", "standby"] {
        assert_eq!(sim.history(device, Record::OrbistVersion)?, ["v1.10.0"]);
    }
    Ok(sim)
}

#[tokio::test(start_paused = true)]
async fn recover_interrupted_member() -> Result {
    let mut sim = interrupted_rollout().await?;
    for _ in 0..2 {
        sim.kill("worker");
        sim.restart("worker");
    }
    assert_eq!(
        sim.history("worker", Record::UpdateData)?,
        ["v1.10.0", "compatible"]
    );
    assert_eq!(sim.history("worker", Record::OrbistVersion)?, ["v1.10.0"]);
    assert_eq!(
        sim.history("worker", Record::UpdateHistory("default"))?,
        ["v1.10.0"]
    );
    let events = sim.history("worker", Record::UpdateEvents)?;
    for phase in ["staged", "healthy", "admitting"] {
        assert_eq!(events.iter().filter(|event| *event == phase).count(), 1);
    }
    sim.act("home", Action::Updater("recheck fleet"))?;
    sim.act("home", Action::Start("next", "worker"))?;
    assert_eq!(sim.history("worker", Record::Running)?, ["next"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn withhold_work_from_interrupted_member() -> Result {
    let mut sim = interrupted_rollout().await?;
    sim.act("home", Action::Start("early", "worker"))?;
    sim.act("home", Action::Updater("recheck fleet"))?;
    sim.act("home", Action::Start("still migrating", "worker"))?;
    sim.kill("worker");
    sim.restart("worker");
    sim.act("home", Action::Start("before recheck", "worker"))?;
    assert_eq!(
        sim.history("worker", Record::Running)?,
        Vec::<String>::new()
    );
    Ok(())
}
