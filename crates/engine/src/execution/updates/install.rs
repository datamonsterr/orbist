use orbist_fleet::Durable;

use super::{
    Blocker, Drain, Phase, UpdateError, UpdateHost, UpdateState, load,
    manifest::ReleaseManifest,
    notice::Upgrade,
    save,
    verify::{fetch, verify},
};

#[derive(Debug, Clone, Copy)]
pub enum InstallStep<'a> {
    Stage(&'a [u8]),
    Swap,
    Migrate,
    Health,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallError {
    Crashed,
    Failed(String),
}

pub fn update_now(
    journal: &mut impl Durable,
    name: &str,
    host: &mut impl UpdateHost,
) -> Result<(), UpdateError> {
    let mut machine = load(journal, name)?;
    if !machine.admits() {
        return Ok(());
    }
    if machine.phase != Phase::Available && !machine.check() {
        return save(journal, name, &machine);
    }
    let Some(offered) = machine.manifest()? else {
        return save(journal, name, &machine);
    };
    machine.enter(Phase::Downloading);
    machine.enter(Phase::Verifying);
    let raw = machine.offered.clone().unwrap_or_default();
    if let Err(rejection) = verify(&raw, &offered, &machine.installation.version, host) {
        machine.reject(&rejection.to_string());
        return save(journal, name, &machine);
    }
    machine.enter(Phase::Draining);
    machine.target.clone_from(&machine.offered);
    machine.status = vec!["draining".to_owned()];
    save(journal, name, &machine)?;
    advance(journal, name, host)
}

pub fn advance(
    journal: &mut impl Durable,
    name: &str,
    host: &mut impl UpdateHost,
) -> Result<(), UpdateError> {
    let mut machine = load(journal, name)?;
    if machine.phase != Phase::Draining {
        return Ok(());
    }
    let Some(target) = machine.targeted()? else {
        return Ok(());
    };
    match host.drain() {
        Drain::Busy => Ok(()),
        Drain::Blocked(blocker) => {
            machine.defer(blocker);
            save(journal, name, &machine)
        }
        Drain::Quiet => commit(journal, name, &mut machine, &target, host),
    }
}

pub fn cancel(journal: &mut impl Durable, name: &str) -> Result<(), UpdateError> {
    let mut machine = load(journal, name)?;
    if machine.phase == Phase::Draining {
        machine.defer(Blocker::Cancelled);
    }
    save(journal, name, &machine)
}

pub fn scheduled_check(
    journal: &mut impl Durable,
    name: &str,
    host: &mut impl UpdateHost,
) -> Result<(), UpdateError> {
    let mut machine = load(journal, name)?;
    let available = machine.check();
    save(journal, name, &machine)?;
    if available && machine.automatic {
        update_now(journal, name, host)?;
    }
    Ok(())
}

fn commit(
    journal: &mut impl Durable,
    name: &str,
    machine: &mut UpdateState,
    offered: &ReleaseManifest,
    host: &mut impl UpdateHost,
) -> Result<(), UpdateError> {
    let bytes = fetch(offered, host)?;
    host.apply(&offered.version, InstallStep::Stage(&bytes))?;
    machine.enter(Phase::Staged);
    machine.enter(Phase::Restarting);
    save(journal, name, machine)?;
    restart(journal, name, machine, offered, host)
}

pub fn recover(
    journal: &mut impl Durable,
    name: &str,
    host: &mut impl UpdateHost,
) -> Result<(), UpdateError> {
    let mut machine = load(journal, name)?;
    match (machine.phase, machine.targeted()?) {
        (Phase::Staged | Phase::Restarting, Some(target)) => {
            restart(journal, name, &mut machine, &target, host)
        }
        _ => advance(journal, name, host),
    }
}

fn restart(
    journal: &mut impl Durable,
    name: &str,
    machine: &mut UpdateState,
    offered: &ReleaseManifest,
    host: &mut impl UpdateHost,
) -> Result<(), UpdateError> {
    for step in [InstallStep::Swap, InstallStep::Migrate, InstallStep::Health] {
        match host.apply(&offered.version, step) {
            Ok(()) => {}
            Err(InstallError::Crashed) => return Err(UpdateError::Interrupted),
            Err(InstallError::Failed(reason)) => {
                return roll_back(journal, name, machine, &offered.version, reason, host);
            }
        }
    }
    machine.enter(Phase::Healthy);
    machine.enter(Phase::Admitting);
    machine.installation.version.clone_from(&offered.version);
    machine.installation.channel = offered.channel;
    machine.history.push(Upgrade::from_manifest(offered));
    machine.target = None;
    machine.status = vec!["healthy".to_owned()];
    save(journal, name, machine)
}

fn roll_back(
    journal: &mut impl Durable,
    name: &str,
    machine: &mut UpdateState,
    failed: &str,
    reason: String,
    host: &mut impl UpdateHost,
) -> Result<(), UpdateError> {
    machine.target = None;
    if host.restore(&machine.installation.version) {
        machine.phase = Phase::Idle;
        machine.blocked.push(failed.to_owned());
        machine.status = vec![
            "rolled back".to_owned(),
            reason,
            "manual recovery".to_owned(),
        ];
    } else {
        machine.phase = Phase::Stranded;
        machine.status = vec!["manual recovery".to_owned(), "missing backup".to_owned()];
    }
    save(journal, name, machine)
}
