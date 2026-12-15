use std::collections::BTreeSet;

use orbist_engine::execution::{
    self, Attestation, Blocker, Census, Drain, InstallError, InstallOwner, InstallStep,
    Installation, Peers, Proposal, ProposalRefusal, ReleaseChannel, UpdateConsent, UpdateError,
    UpdateHost, save_point, start_attempt,
};
use orbist_fleet::{Durable, hex};
use orbist_store::Store;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::{Action, Record, Unsupported};
use crate::{
    Sim,
    world::{FAILED, Scratch, World},
};

const BASE: &str = "https://datamonsterr.github.io/orbist/";

pub(crate) struct Disk {
    store: Store,
    _directory: Scratch,
}

impl Disk {
    fn create() -> Result<Self, Unsupported> {
        let directory = Scratch::new()?;
        let store = Store::open(&directory.path().join("updates.redb")).map_err(|_| FAILED)?;
        Ok(Self {
            store,
            _directory: directory,
        })
    }
}

#[derive(Default)]
pub(crate) struct Rig {
    offered: Option<(String, String)>,
    faults: BTreeSet<String>,
    drain: Drain,
    crash: Option<String>,
    data: String,
    backup: Option<String>,
    unopened: bool,
    placed: Vec<String>,
    changes: Vec<(String, String, String, Option<u32>)>,
    opens: Vec<String>,
}

impl UpdateHost for Rig {
    fn drain(&mut self) -> Drain {
        self.drain
    }

    fn target(&self) -> (String, String) {
        ("linux".to_owned(), "x86_64".to_owned())
    }

    fn download(&mut self, url: &str) -> Option<Vec<u8>> {
        Some(url.as_bytes().to_vec())
    }

    fn restore(&mut self, _version: &str) -> bool {
        if self.has("backup missing after incompatible migration") {
            self.unopened = true;
            return false;
        }
        if let Some(backup) = self.backup.take() {
            self.data = backup;
        }
        true
    }

    fn metadata_signed(&self, _manifest: &str) -> bool {
        !self.has("unsigned metadata") && !self.has("invalid local signature")
    }

    fn platform_signed(&self, _payload: &[u8]) -> bool {
        !self.has("invalid platform signature")
    }

    fn free_bytes(&self) -> u64 {
        if self.has("insufficient space") {
            0
        } else {
            u64::MAX
        }
    }

    fn reads_current_data(&self, _version: &str) -> bool {
        !self.has("incompatible records")
    }

    fn apply(&mut self, version: &str, step: InstallStep<'_>) -> Result<(), InstallError> {
        let point = match step {
            InstallStep::Stage(_) => {
                self.backup = Some(self.data.clone());
                "after staging"
            }
            InstallStep::Swap => "after atomic swap",
            InstallStep::Migrate => {
                version.clone_into(&mut self.data);
                "during data migration"
            }
            InstallStep::Health => "before health confirmation",
        };
        if self.crash.as_deref() == Some(point) {
            self.crash = None;
            return Err(InstallError::Crashed);
        }
        let failure = match step {
            InstallStep::Swap => "restart failed",
            InstallStep::Migrate => "migration failed",
            InstallStep::Health => "health check failed",
            InstallStep::Stage(_) => return Ok(()),
        };
        if self.has(failure) {
            return Err(InstallError::Failed(failure.to_owned()));
        }
        Ok(())
    }
}

impl Rig {
    fn has(&self, fault: &str) -> bool {
        self.faults.contains(fault)
    }

    fn manifest(&self) -> Option<String> {
        let (version, channel) = self.offered.as_ref()?;
        let url = format!("https://releases.example/{version}/orbist.tar.gz");
        let digest = if self.has("wrong digest") {
            "0".repeat(64)
        } else {
            hex(&Sha256::digest(url.as_bytes()))
        };
        let os = if self.has("wrong OS") {
            "windows"
        } else {
            "linux"
        };
        let arch = if self.has("wrong architecture") {
            "arm64"
        } else {
            "x86_64"
        };
        let artifact = json!({"os": os, "arch": arch, "url": url, "sha256": digest});
        let changes: Vec<_> = self
            .changes
            .iter()
            .map(|(title, body, page, _)| {
                json!({"id": title, "title": title, "body": body, "docsPages": [page]})
            })
            .collect();
        let mut ranked: Vec<(u32, &String)> = self
            .changes
            .iter()
            .filter_map(|(title, _, _, rank)| rank.map(|rank| (rank, title)))
            .collect();
        ranked.sort();
        let highlights: Vec<&String> = ranked.into_iter().map(|(_, id)| id).collect();
        let artifacts = if self.has("no artifact") {
            vec![]
        } else if self.has("duplicate target") {
            vec![artifact.clone(), artifact]
        } else {
            vec![artifact]
        };
        let notes = if self.has("insecure release notes URL") {
            "http://datamonsterr.github.io/orbist/docs/whats-new/".to_owned()
        } else {
            format!("{BASE}docs/whats-new/")
        };
        let minimum = if self.has("minimum v2.0.0") {
            "v2.0.0"
        } else {
            "v0.0.0"
        };
        Some(
            json!({
                "schemaVersion": if self.has("unknown schema") { 2 } else { 1 },
                "version": version,
                "channel": channel,
                "minSupportedVersion": minimum,
                "releaseNotesUrl": notes,
                "highlights": highlights,
                "changes": changes,
                "artifacts": artifacts,
            })
            .to_string(),
        )
    }
}

struct Crew<'a> {
    world: &'a mut World,
}

impl Peers for Crew<'_> {
    fn reachable(&mut self, member: &str) -> bool {
        self.world.connected(&self.world.home, member)
    }

    fn quorum_without(&mut self, member: &str) -> bool {
        self.world
            .rigs
            .keys()
            .any(|peer| peer != member && self.world.connected(&self.world.home, peer))
    }

    fn census(&mut self, restarting: &str) -> Census {
        let home = &self.world.home;
        let cut = self
            .world
            .rigs
            .keys()
            .filter(|peer| {
                *peer != restarting && *peer != home && !self.world.connected(home, peer)
            })
            .count();
        let dropped = self
            .world
            .rigs
            .get(restarting)
            .is_some_and(|rig| rig.has("peer drops during restart"));
        Census {
            offline: 1 + cut + usize::from(dropped),
            quorum: !dropped && self.quorum_without(restarting),
        }
    }

    fn propose(&mut self, member: &str, proposal: &Proposal) -> Result<Census, ProposalRefusal> {
        let census = self.census(member);
        let (Some(rig), Some(disk)) = (
            self.world.rigs.get_mut(member),
            self.world.disks.get_mut(member),
        ) else {
            return Err(ProposalRefusal::Incomplete);
        };
        let consent = if rig.has("unauthorized coordinator") {
            UpdateConsent::UnknownCoordinator
        } else if rig.has("worker permission revoked") {
            UpdateConsent::Revoked
        } else if rig.has("worker refused") {
            UpdateConsent::Declined
        } else {
            UpdateConsent::Granted
        };
        let seen = proposal.epoch + u64::from(rig.has("stale coordinator epoch"));
        execution::accept_proposal(&mut disk.store, member, proposal, consent, seen, rig)
            .unwrap_or(Err(ProposalRefusal::Incomplete))
            .map(|()| census)
    }

    fn attest(&mut self, member: &str) -> Option<Attestation> {
        let rig = self.world.rigs.get(member)?;
        let disk = self.world.disks.get(member)?;
        let state = execution::update_state(&disk.store, member).ok()?;
        let fresh = state.admits() && !rig.has("stale attestation");
        let installed = state.installation;
        Some(Attestation {
            version: installed.version,
            channel: installed.channel,
            fresh,
            authentic: !rig.has("unauthenticated attestation"),
        })
    }
}

fn read_notice(
    journal: &mut Store,
    rig: &mut Rig,
    device: &str,
    profile: &str,
    command: &str,
) -> Result<(), Unsupported> {
    if command == "dismiss" {
        return execution::dismiss_whats_new(journal, device, profile).map_err(|_| FAILED);
    }
    let Some(upgrade) = execution::whats_new(journal, device, profile).map_err(|_| FAILED)? else {
        return Ok(());
    };
    match command.strip_prefix("open ") {
        Some("full notes") => rig.opens.push(upgrade.notes_url),
        Some(page) => rig.opens.push(upgrade.docs_url(page)),
        None => {}
    }
    Ok(())
}

fn card(upgrade: execution::Upgrade) -> Vec<String> {
    let summary = if upgrade.highlights.is_empty() {
        vec![format!("{} changes", upgrade.changes)]
    } else {
        upgrade
            .highlights
            .into_iter()
            .flat_map(|change| {
                [change.title, change.body]
                    .into_iter()
                    .chain(change.docs_pages)
            })
            .collect()
    };
    [upgrade.version, upgrade.channel.name().to_owned()]
        .into_iter()
        .chain(summary)
        .chain(["What's New".to_owned()])
        .collect()
}

fn quiet_command(journal: &mut Store, device: &str, command: &str) -> Result<(), Unsupported> {
    let outcome = if command == "cancel" {
        execution::cancel_update(journal, device)
    } else {
        execution::check_updates(journal, device)
    };
    outcome.map_err(|_| FAILED)
}

fn survive(outcome: &Result<(), UpdateError>) -> Result<(), Unsupported> {
    match outcome {
        Ok(()) | Err(UpdateError::Interrupted) => Ok(()),
        Err(_) => Err(FAILED),
    }
}

fn channel(name: &str) -> ReleaseChannel {
    if name == "alpha" {
        ReleaseChannel::Alpha
    } else {
        ReleaseChannel::Stable
    }
}

fn owner(name: &str) -> InstallOwner {
    match name.split_once(':') {
        Some(("winget", id)) => InstallOwner::Winget(id.to_owned()),
        _ => match name {
            "direct" => InstallOwner::Direct,
            "brew" => InstallOwner::Brew,
            "ios" => InstallOwner::AppStore,
            "android" => InstallOwner::GooglePlay,
            _ => InstallOwner::Unknown,
        },
    }
}

impl Sim {
    pub(super) fn updating(
        &mut self,
        device: &str,
        action: Action<'_>,
    ) -> Result<bool, Unsupported> {
        if let Action::Installed(version, name, install_owner) = action {
            self.install_rig(device, version, name, install_owner)?;
            return Ok(true);
        }
        if !self.world.rigs.contains_key(device) {
            return Ok(false);
        }
        if let Action::Release("deploy", _) = action {
            self.act("home", Action::Grant("app", "deploy"))?;
            return Ok(false);
        }
        if let Action::Start(task, worker) = action
            && worker != self.home
            && self.world.rigs.contains_key(worker)
        {
            return self.place(task, worker);
        }
        if let Action::Updater(command @ ("update fleet" | "recheck fleet")) = action {
            self.fleet(device, command)?;
            return Ok(true);
        }
        let drain = self.drain_state(device)?;
        let mut shared = self.world.journal(&self.world.home)?;
        let (Some(rig), Some(disk)) = (
            self.world.rigs.get_mut(device),
            self.world.disks.get_mut(device),
        ) else {
            return Ok(false);
        };
        let journal = &mut disk.store;
        let before = execution::update_state(journal, device).map_err(|_| FAILED)?;
        rig.drain = drain;
        match action {
            Action::CrashAt(
                point @ ("after staging"
                | "after atomic swap"
                | "during data migration"
                | "before health confirmation"),
            ) => rig.crash = Some(point.to_owned()),
            Action::Start(_, worker) if worker == device && !before.admits() => {}
            Action::Start(task, worker) if worker == device => {
                start_attempt(&mut shared, task).map_err(|_| FAILED)?;
                return Ok(false);
            }
            Action::Checkpoint(task) if device == self.home => {
                save_point(&mut shared, task, "checkpoint").map_err(|_| FAILED)?;
            }
            Action::Updater("continue") => {
                survive(&execution::advance_update(journal, device, rig))?;
            }
            Action::UpdateChange(title, body, page, rank) => {
                rig.changes
                    .push((title.to_owned(), body.to_owned(), page.to_owned(), rank));
                if let Some(manifest) = rig.manifest() {
                    execution::offer_release(journal, device, &manifest).map_err(|_| FAILED)?;
                }
            }
            Action::UpdateProfile(profile, command) => {
                read_notice(journal, rig, device, profile, command)?;
            }
            Action::UpdateFault(fault) => {
                rig.faults.insert(fault.to_owned());
                if let Some(manifest) = rig.manifest() {
                    execution::offer_release(journal, device, &manifest).map_err(|_| FAILED)?;
                }
            }
            Action::OfferUpdate(version, feed) => {
                rig.offered = Some((version.to_owned(), feed.to_owned()));
                let manifest = rig.manifest().ok_or(FAILED)?;
                execution::offer_release(journal, device, &manifest).map_err(|_| FAILED)?;
            }
            Action::Updater(command @ ("check now" | "cancel")) => {
                quiet_command(journal, device, command)?;
            }
            Action::Updater("update now") => {
                survive(&execution::update_now(journal, device, rig))?;
            }
            Action::Updater("scheduled check") => {
                survive(&execution::scheduled_check(journal, device, rig))?;
            }
            Action::Updater(
                command @ ("enable automatic installation" | "disable automatic installation"),
            ) => {
                let automatic = command.starts_with("enable");
                execution::set_automatic(journal, device, automatic).map_err(|_| FAILED)?;
            }
            Action::Configure("update channel", selection) => {
                execution::select_channel(journal, device, channel(selection))
                    .map_err(|_| FAILED)?;
            }
            _ => return Ok(false),
        }
        let after = execution::update_state(journal, device).map_err(|_| FAILED)?;
        if device == self.home && after.installation.version != before.installation.version {
            self.await_workers()?;
            self.restart_service("update")?;
        }
        Ok(true)
    }

    fn install_rig(
        &mut self,
        device: &str,
        version: &str,
        name: &str,
        install_owner: &str,
    ) -> Result<(), Unsupported> {
        let installation = Installation {
            version: version.to_owned(),
            channel: channel(name),
            owner: owner(install_owner),
        };
        if !self.world.disks.contains_key(device) {
            self.world.disks.insert(device.to_owned(), Disk::create()?);
        }
        let disk = self.world.disks.get_mut(device).ok_or(FAILED)?;
        execution::register_install(&mut disk.store, device, installation).map_err(|_| FAILED)?;
        let rig = self.world.rigs.entry(device.to_owned()).or_default();
        version.clone_into(&mut rig.data);
        Ok(())
    }

    fn place(&mut self, task: &str, worker: &str) -> Result<bool, Unsupported> {
        let home = self.world.disks.get(&self.home).ok_or(FAILED)?;
        let admitted = execution::update_state(&home.store, &self.home)
            .map_err(|_| FAILED)?
            .places(worker);
        if !admitted {
            return Ok(true);
        }
        if let Some(rig) = self.world.rigs.get_mut(worker) {
            rig.placed.push(task.to_owned());
        }
        Ok(false)
    }

    fn await_workers(&mut self) -> Result<(), Unsupported> {
        let home = self.home.clone();
        let members: Vec<String> = self.world.rigs.keys().cloned().collect();
        let mut disk = self.world.disks.remove(&home).ok_or(FAILED)?;
        let mut peers = Crew {
            world: &mut self.world,
        };
        let outcome = execution::await_returning(&mut disk.store, &home, &members, &mut peers);
        self.world.disks.insert(home, disk);
        outcome.map_err(|_| FAILED)
    }

    fn fleet(&mut self, device: &str, command: &str) -> Result<(), Unsupported> {
        let home = self.home.clone();
        let members: Vec<String> = self.world.rigs.keys().cloned().collect();
        let epoch = self.world.journal(&home)?.authority().ok_or(FAILED)?;
        let mut disk = self.world.disks.remove(device).ok_or(FAILED)?;
        let mut host = self.world.rigs.remove(device).ok_or(FAILED)?;
        let before = execution::update_state(&disk.store, device).map_err(|_| FAILED)?;
        let mut peers = Crew {
            world: &mut self.world,
        };
        let outcome = if command == "update fleet" {
            execution::roll_fleet(
                &mut disk.store,
                device,
                &members,
                epoch,
                &mut host,
                &mut peers,
            )
        } else {
            execution::recheck_fleet(&mut disk.store, device, &mut peers)
        };
        let after = execution::update_state(&disk.store, device).map_err(|_| FAILED)?;
        self.world.disks.insert(device.to_owned(), disk);
        self.world.rigs.insert(device.to_owned(), host);
        outcome.map_err(|_| FAILED)?;
        if device == home && after.installation.version != before.installation.version {
            self.restart_service("update")?;
        }
        Ok(())
    }

    pub(crate) fn recover_update(&mut self, device: &str) -> Result<(), Unsupported> {
        if !self.world.rigs.contains_key(device) {
            return Ok(());
        }
        let drain = self.drain_state(device)?;
        let (Some(rig), Some(disk)) = (
            self.world.rigs.get_mut(device),
            self.world.disks.get_mut(device),
        ) else {
            return Ok(());
        };
        rig.drain = drain;
        let journal = &mut disk.store;
        let before = execution::update_state(journal, device).map_err(|_| FAILED)?;
        survive(&execution::recover_update(journal, device, rig))?;
        let after = execution::update_state(journal, device).map_err(|_| FAILED)?;
        if device == self.home && after.installation.version != before.installation.version {
            self.restart_service("update")?;
        }
        Ok(())
    }

    fn drain_state(&self, device: &str) -> Result<Drain, Unsupported> {
        let rig = self
            .world
            .rigs
            .get(device)
            .ok_or(Unsupported("no machine"))?;
        if rig.has("timeout") {
            return Ok(Drain::Blocked(Blocker::Timeout));
        }
        if rig.has("uncertain effect") {
            return Ok(Drain::Blocked(Blocker::UncertainEffect));
        }
        if device != self.home {
            return Ok(Drain::Quiet);
        }
        let peers: Vec<&String> = self
            .world
            .rigs
            .keys()
            .filter(|peer| *peer != device)
            .collect();
        if !peers.is_empty() && peers.iter().all(|peer| !self.world.connected(device, peer)) {
            return Ok(Drain::Blocked(Blocker::LostQuorum));
        }
        let journal = self.world.journal(&self.world.home)?;
        let quiet = execution::attempts(&journal)
            .map_err(|_| FAILED)?
            .iter()
            .all(|known| known.finished || known.point.is_some());
        Ok(if quiet { Drain::Quiet } else { Drain::Busy })
    }

    pub(super) fn update_record(
        &self,
        device: &str,
        record: Record<'_>,
    ) -> Option<Result<Vec<String>, Unsupported>> {
        let disk = self.world.disks.get(device)?;
        if matches!(record, Record::Running) && device != self.home {
            return Some(Ok(self
                .world
                .rigs
                .get(device)
                .into_iter()
                .flat_map(|rig| rig.placed.clone())
                .collect()));
        }
        if matches!(record, Record::Running) {
            return Some(self.world.journal(&self.world.home).and_then(|journal| {
                Ok(execution::attempts(&journal)
                    .map_err(|_| FAILED)?
                    .into_iter()
                    .filter(|known| !known.finished)
                    .map(|known| known.task)
                    .collect())
            }));
        }
        if let Record::Resumes(task) = record {
            return Some(self.world.journal(&self.world.home).and_then(|journal| {
                Ok(execution::resumed(&journal)
                    .map_err(|_| FAILED)?
                    .into_iter()
                    .filter(|from| from.starts_with(task))
                    .collect())
            }));
        }
        if matches!(record, Record::UpdateData) {
            return Some(Ok(self
                .world
                .rigs
                .get(device)
                .into_iter()
                .flat_map(|rig| {
                    let reader = if rig.unopened {
                        "unopened"
                    } else {
                        "compatible"
                    };
                    [rig.data.clone(), reader.to_owned()]
                })
                .collect()));
        }
        match record {
            Record::UpdateCard(profile) => {
                return Some(
                    execution::whats_new(&disk.store, device, profile)
                        .map(|upgrade| upgrade.into_iter().flat_map(card).collect())
                        .map_err(|_| FAILED),
                );
            }
            Record::UpdateOpens => {
                return Some(Ok(self
                    .world
                    .rigs
                    .get(device)
                    .into_iter()
                    .flat_map(|rig| rig.opens.clone())
                    .collect()));
            }
            _ => {}
        }
        let field: fn(execution::UpdateState) -> Vec<String> = match record {
            Record::OrbistVersion => |machine| vec![machine.installation.version],
            Record::UpdateStatus => |machine| machine.status,
            Record::UpdateEvents => |machine| machine.events,
            Record::UpdateRollout => |machine| machine.rollout,
            Record::UpdateHistory(_) => |machine| {
                machine
                    .history
                    .into_iter()
                    .map(|upgrade| upgrade.version)
                    .collect()
            },
            _ => return None,
        };
        Some(
            execution::update_state(&disk.store, device)
                .map(field)
                .map_err(|_| FAILED),
        )
    }
}
