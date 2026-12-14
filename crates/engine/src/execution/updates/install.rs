use orbist_fleet::Durable;

use super::{Phase, UpdateError, UpdateHost, UpdateState, load, manifest::ReleaseManifest, save};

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
    if machine.phase != Phase::Available && !machine.check() {
        return save(journal, name, &machine);
    }
    let Some(offered) = machine.manifest()? else {
        return save(journal, name, &machine);
    };
    machine.enter(Phase::Downloading);
    machine.enter(Phase::Verifying);
    machine.enter(Phase::Draining);
    machine.target = machine.offered.clone();
    save(journal, name, &machine)?;
    commit(journal, name, &mut machine, &offered, host)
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

fn payload(offered: &ReleaseManifest, host: &mut impl UpdateHost) -> Option<Vec<u8>> {
    let (os, arch) = host.target();
    let artifact = offered
        .artifacts
        .iter()
        .find(|artifact| artifact.os == os && artifact.arch == arch)?;
    host.download(&artifact.url)
}

fn commit(
    journal: &mut impl Durable,
    name: &str,
    machine: &mut UpdateState,
    offered: &ReleaseManifest,
    host: &mut impl UpdateHost,
) -> Result<(), UpdateError> {
    let bytes = payload(offered, host).ok_or(UpdateError::Missing)?;
    host.apply(&offered.version, InstallStep::Stage(&bytes))?;
    machine.enter(Phase::Staged);
    machine.enter(Phase::Restarting);
    save(journal, name, machine)?;
    host.apply(&offered.version, InstallStep::Swap)?;
    host.apply(&offered.version, InstallStep::Migrate)?;
    host.apply(&offered.version, InstallStep::Health)?;
    machine.enter(Phase::Healthy);
    machine.enter(Phase::Admitting);
    machine.installation.version.clone_from(&offered.version);
    machine.installation.channel = offered.channel;
    machine.target = None;
    save(journal, name, machine)
}
