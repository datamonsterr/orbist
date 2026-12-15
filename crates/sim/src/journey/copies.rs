use std::{fs, path::Path};

use orbist_fleet::{
    AttemptId, CHECKPOINT_FORMAT, Checkpoint, Package, TurnEvidence, capture, receive, received,
    restore,
};
use orbist_store::Store;

use super::{Action, Record, Unsupported};
use crate::{
    Sim,
    world::{FAILED, Scratch},
};

const ATTEMPT: &str = "session";
const RECEIVER: &str = "standby";

pub(crate) struct Shelf {
    store: Store,
    _directory: Scratch,
    restored: Option<Scratch>,
    captures: u64,
}

impl Shelf {
    fn create() -> Result<Self, Unsupported> {
        let directory = Scratch::new()?;
        let store = Store::open(&directory.path().join("copies.redb")).map_err(|_| FAILED)?;
        Ok(Self {
            store,
            _directory: directory,
            restored: None,
            captures: 0,
        })
    }

    fn history(&self) -> Result<Vec<Checkpoint>, Unsupported> {
        received(&self.store, &AttemptId(ATTEMPT.to_owned())).map_err(|_| FAILED)
    }

    fn content(&self, checkpoint: &Checkpoint, name: &str) -> Result<Option<String>, Unsupported> {
        let restored = Scratch::new()?;
        restore(&self.store, checkpoint, restored.path()).map_err(|_| FAILED)?;
        Ok(fs::read_to_string(restored.path().join(name)).ok())
    }
}

fn evidence() -> TurnEvidence {
    TurnEvidence {
        attempt: AttemptId(ATTEMPT.to_owned()),
        objective: String::new(),
        acceptance: Vec::new(),
        completed: Vec::new(),
        tool_results: Vec::new(),
        provider_session: None,
        artifacts: Vec::new(),
    }
}

fn read(directory: &Path, name: &str) -> Vec<String> {
    fs::read_to_string(directory.join(name))
        .ok()
        .into_iter()
        .collect()
}

impl Sim {
    pub(super) fn copying(
        &mut self,
        device: &str,
        action: Action<'_>,
    ) -> Result<bool, Unsupported> {
        match action {
            Action::Checkpoint(_) if self.world.folders.contains_key(device) => {
                self.ship_copy(device)?;
            }
            Action::Restore(wanted) if self.world.copies.contains_key(device) => {
                self.restore_copy(device, wanted)?;
            }
            Action::Fault(
                fault
                @ ("reordered" | "duplicate" | "corrupt" | "wrong base" | "unsupported delta"),
            ) => {
                self.world
                    .transit
                    .insert(device.to_owned(), fault.to_owned());
            }
            Action::CrashAt(point @ ("disk full" | "before commit" | "after commit"))
                if device == RECEIVER =>
            {
                self.world
                    .transit
                    .insert(device.to_owned(), point.to_owned());
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn shelf(&mut self, device: &str) -> Result<&mut Shelf, Unsupported> {
        if !self.world.copies.contains_key(device) {
            self.world
                .copies
                .insert(device.to_owned(), Shelf::create()?);
        }
        self.world.copies.get_mut(device).ok_or(FAILED)
    }

    fn ship_copy(&mut self, device: &str) -> Result<(), Unsupported> {
        let root = self
            .world
            .folders
            .get(device)
            .map(|folder| folder.path().to_owned())
            .ok_or(FAILED)?;
        let sender = self.shelf(device)?;
        sender.captures += 1;
        let sequence = sender.captures;
        capture(&root, evidence(), &mut sender.store, sequence).map_err(|_| FAILED)?;
        let attempt = AttemptId(ATTEMPT.to_owned());
        let mut package = Package::latest(&sender.store, &attempt)
            .map_err(|_| FAILED)?
            .ok_or(FAILED)?;
        let receiver = self.receiver(device);
        if let Some(reason) = self.world.faults.get(&receiver).cloned() {
            return self.world.refuse(device, &reason);
        }
        if !self.world.connected(device, &receiver) || !self.world.running(&receiver) {
            return Ok(());
        }
        let fault = self
            .world
            .transit
            .get(&receiver)
            .or_else(|| self.world.transit.get(device))
            .cloned();
        self.world.transit.remove(device);
        match fault.as_deref() {
            Some("corrupt") => {
                for content in package.blobs.values_mut() {
                    "AAAA".clone_into(content);
                }
            }
            Some("wrong base") => package.checkpoint.base = Some("0".repeat(40)),
            Some("unsupported delta") => package.format = CHECKPOINT_FORMAT + 1,
            Some("disk full" | "before commit") => return Ok(()),
            _ => {}
        }
        let older = (fault.as_deref() == Some("reordered"))
            .then(|| {
                self.world
                    .copies
                    .get(&receiver)
                    .and_then(|kept| kept.history().ok())
                    .and_then(|history| history.into_iter().next())
            })
            .flatten();
        let kept = self.shelf(&receiver)?;
        let mut outcome = receive(&mut kept.store, &package);
        if fault.as_deref() == Some("duplicate") {
            outcome = receive(&mut kept.store, &package);
        }
        if let Some(older) = older {
            let stale = Package {
                checkpoint: older,
                ..package.clone()
            };
            let _superseded = receive(&mut kept.store, &stale).is_err();
        }
        if fault.as_deref() == Some("after commit") {
            self.world.transit.remove(&receiver);
            self.kill(&receiver);
        }
        if outcome.is_err() {
            self.world.held_claims.push("checkpoint".to_owned());
        }
        Ok(())
    }

    pub(super) fn keep_copy(&mut self, root: &Path) -> Result<(), Unsupported> {
        let home = self.home.clone();
        let sequence = self.shelf(&home)?.history()?.len();
        let mut sender = Shelf::create()?;
        let sequence = u64::try_from(sequence).map_err(|_| FAILED)? + 1;
        capture(root, evidence(), &mut sender.store, sequence).map_err(|_| FAILED)?;
        let package = Package::latest(&sender.store, &AttemptId(ATTEMPT.to_owned()))
            .map_err(|_| FAILED)?
            .ok_or(FAILED)?;
        receive(&mut self.shelf(&home)?.store, &package).map_err(|_| FAILED)
    }

    pub(super) fn restore_kept(&mut self, into: &Path) -> Result<(), Unsupported> {
        let home = self.home.clone();
        let kept = self.shelf(&home)?;
        let latest = kept.history()?.pop().ok_or(Unsupported("no checkpoint"))?;
        restore(&kept.store, &latest, into).map_err(|_| FAILED)
    }

    fn receiver(&self, sender: &str) -> String {
        if sender == RECEIVER {
            self.home.clone()
        } else {
            RECEIVER.to_owned()
        }
    }

    fn restore_copy(&mut self, device: &str, wanted: &str) -> Result<(), Unsupported> {
        self.world.transit.remove(device);
        let kept = self.shelf(device)?;
        let history = kept.history()?;
        let chosen = if wanted == "latest" {
            history.last().cloned()
        } else {
            let mut found = None;
            for checkpoint in history {
                if kept.content(&checkpoint, "src")?.as_deref() == Some(wanted) {
                    found = Some(checkpoint);
                }
            }
            found
        };
        let checkpoint = chosen.ok_or(Unsupported("no checkpoint"))?;
        let restored = Scratch::new()?;
        restore(&kept.store, &checkpoint, restored.path()).map_err(|_| FAILED)?;
        kept.restored = Some(restored);
        Ok(())
    }

    pub(super) fn copied_record(
        &self,
        device: &str,
        record: Record<'_>,
    ) -> Option<Result<Vec<String>, Unsupported>> {
        if self.world.copies.is_empty() {
            return None;
        }
        let kept = self.world.copies.get(device);
        let confirmed = |kept: &Shelf| -> Result<Vec<String>, Unsupported> {
            let mut versions = Vec::new();
            for checkpoint in kept.history()? {
                versions.extend(kept.content(&checkpoint, "src")?);
            }
            Ok(versions)
        };
        match record {
            Record::File(name) => Some(Ok(kept
                .and_then(|kept| kept.restored.as_ref())
                .map_or_else(Vec::new, |restored| read(restored.path(), name)))),
            Record::Checkpoints => kept.map(confirmed),
            Record::LastConfirmed => {
                let receiver = self.world.copies.get(RECEIVER)?;
                Some(
                    confirmed(receiver)
                        .map(|versions| versions.into_iter().next_back().into_iter().collect()),
                )
            }
            _ => None,
        }
    }
}
