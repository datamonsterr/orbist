use super::{
    CloudView, Id, Path, Reply, RepoChoice, Request, Result, Runtime, STATE, ScanMode, checked,
    digest, put,
};
use orbist_engine::inventory::{
    DeviceId, GitInventory, InventoryChange, InventoryItem, InventoryMemory, ItemId,
    SanitizedValue, Tombstone,
};
use orbist_fleet::Coordinator;
use orbist_store::Scope;

const RECORD: &str = "personal-cloud/inventory";
const UNAVAILABLE: &str = "Check inventory consent and the selected repository";
const INVALID: &str = "Inspect the latest inventory before editing";

fn handle(item: &ItemId) -> Result<Id> {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&digest(item)?[..8]);
    Id::new(u64::from_be_bytes(bytes) >> 1).map_err(|_| INVALID)
}

fn memory(home: &Coordinator) -> Result<InventoryMemory> {
    let mut memory = InventoryMemory::new(DeviceId::new("local").map_err(|_| INVALID)?);
    if let Some(record) = home
        .records(Scope::Engine)
        .map_err(|_| INVALID)?
        .into_iter()
        .find(|r| r.key == RECORD)
    {
        let (items, tombstones): (Vec<InventoryItem>, Vec<Tombstone>) =
            serde_json::from_value(record.value).map_err(|_| INVALID)?;
        memory.merge_remote(&items, &tombstones);
    }
    Ok(memory)
}

impl Runtime {
    pub(crate) fn poll_inventory(&mut self, home: &mut Coordinator, data: &Path) -> Result<()> {
        orbist_trace::skip!("Inventory polling can reveal private machine details");
        if self.inventory.is_none() {
            return Ok(());
        }
        let mut view = self.read_state(home)?;
        if view.inventory.mode != ScanMode::Continuous {
            return Ok(());
        }
        let (scanner, adapter) = self.inventory.as_mut().ok_or(UNAVAILABLE)?;
        let Some(delta) = scanner
            .poll_incremental(adapter.as_mut())
            .map_err(|_| UNAVAILABLE)?
        else {
            return Ok(());
        };
        let mut memory = memory(home)?;
        memory.apply_delta(&delta).map_err(|_| INVALID)?;
        view.proof = None;
        view.revision = view.revision.checked_add(1).ok_or(INVALID)?;
        self.save_inventory(home, &mut view, &memory, data)
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn inventory_change(
        &mut self,
        home: &mut Coordinator,
        view: &mut CloudView,
        request: &Request,
        data: &Path,
    ) -> Result<Reply> {
        orbist_trace::event!("cloud.inventory_change");
        let mut memory = memory(home)?;
        match request {
            Request::ScanMachine(change) => {
                let scan = checked(view, change)?;
                if scan.device != view.inventory.device {
                    return Err(UNAVAILABLE);
                }
                if scan.mode == ScanMode::Off {
                    if let Some((scanner, _)) = &mut self.inventory {
                        scanner.withdraw_consent();
                    }
                    view.inventory.mode = ScanMode::Off;
                    return Ok(Reply::Inventory(view.inventory.clone()));
                }
                let (scanner, adapter) = self.inventory.as_mut().ok_or(UNAVAILABLE)?;
                let delta = if scan.mode == ScanMode::Continuous {
                    scanner.start_continuous(adapter.as_mut())
                } else {
                    scanner.scan_once(adapter.as_mut())
                }
                .map_err(|_| UNAVAILABLE)?;
                memory.apply_delta(&delta).map_err(|_| INVALID)?;
                view.inventory.mode = scan.mode;
            }
            Request::EditInventory(change) => {
                let edit = checked(view, change)?;
                if edit.device != view.inventory.device {
                    return Err(INVALID);
                }
                let item = memory
                    .inspect()
                    .items
                    .into_keys()
                    .find(|i| handle(i) == Ok(edit.item))
                    .ok_or(INVALID)?;
                let update = match edit.correction {
                    Some(id) => InventoryChange::Correct(
                        item,
                        self.corrections.get(&id).ok_or(INVALID)?.clone(),
                    ),
                    None => InventoryChange::Forget(item),
                };
                memory.apply_change(update).map_err(|_| INVALID)?;
            }
            Request::CorrectInventory {
                device,
                item,
                value,
            } => {
                if *device != view.inventory.device {
                    return Err(INVALID);
                }
                let item = memory
                    .inspect()
                    .items
                    .into_keys()
                    .find(|i| handle(i) == Ok(*item))
                    .ok_or(INVALID)?;
                let sanitized = SanitizedValue::Text(value.trim().to_owned());
                orbist_engine::inventory::sanitize::sanitize_value_checked(
                    &sanitized,
                    &orbist_engine::inventory::VaultCatalog::default(),
                )
                .map_err(|_| "Refused sensitive or invalid inventory value")?;
                let update = InventoryChange::Correct(item, sanitized);
                memory.apply_change(update).map_err(|_| INVALID)?;
            }
            Request::SetInventoryPush { device, opt_in } => {
                if *device != view.inventory.device {
                    return Err(INVALID);
                }
                view.inventory.push_opt_in = *opt_in;
                if !*opt_in && view.inventory.repo != RepoChoice::Local {
                    view.inventory.repo = RepoChoice::Local;
                }
                view.proof = None;
                home.commit_with(None, &[put(STATE.into(), view.revision, view)?])
                    .map_err(|_| UNAVAILABLE)?;
                return Ok(Reply::Inventory(view.inventory.clone()));
            }
            Request::ConfigureInventory(change) => {
                let repo = checked(view, change)?;
                if *repo != RepoChoice::Local
                    && !view.inventory.push_opt_in
                    && !self.repositories.iter().any(|(r, _)| r == repo)
                {
                    return Err(UNAVAILABLE);
                }
                view.inventory.repo.clone_from(repo);
                view.proof = None;
                home.commit_with(None, &[put(STATE.into(), view.revision, view)?])
                    .map_err(|_| UNAVAILABLE)?;
                return Ok(Reply::Inventory(view.inventory.clone()));
            }
            _ => return Err(INVALID),
        }
        view.proof = None;
        self.save_inventory(home, view, &memory, data)?;
        Ok(Reply::Inventory(view.inventory.clone()))
    }

    fn save_inventory(
        &self,
        home: &mut Coordinator,
        view: &mut CloudView,
        memory: &InventoryMemory,
        data: &Path,
    ) -> Result<()> {
        orbist_trace::skip!("Persists inventory memory; caller records the inventory transition");
        let local;
        let repo = if view.inventory.repo == RepoChoice::Local {
            let root = data.join("inventory");
            if root.is_symlink() {
                return Err(UNAVAILABLE);
            }
            local = if root.exists() {
                GitInventory::open_existing(&root, "machines")
            } else {
                GitInventory::init_local(&root, "machines")
            }
            .map_err(|_| UNAVAILABLE)?;
            &local
        } else {
            &self
                .repositories
                .iter()
                .find(|(r, _)| *r == view.inventory.repo)
                .ok_or(UNAVAILABLE)?
                .1
        };
        let snapshot = memory.inspect();
        let base = repo.head_commit().map_err(|_| UNAVAILABLE)?;
        repo.commit_view(
            &snapshot,
            base.as_ref()
                .map(orbist_engine::inventory::CommitId::as_str),
            "Inventory",
        )
        .map_err(|_| UNAVAILABLE)?;
        view.inventory.items.clear();
        for item in snapshot.items.values() {
            let value = match &item.value {
                SanitizedValue::Text(text) => text.clone(),
                SanitizedValue::VaultRef(reference) => reference.clone(),
                other => serde_json::to_string(other).map_err(|_| INVALID)?,
            };
            view.inventory
                .items
                .insert(handle(&item.id)?, format!("{} · {value}", item.id.key));
        }
        let state = (
            snapshot.items.into_values().collect::<Vec<_>>(),
            snapshot.tombstones.into_values().collect::<Vec<_>>(),
        );
        home.commit_with(
            None,
            &[
                put(RECORD.into(), view.revision, &state)?,
                put(STATE.into(), view.revision, view)?,
            ],
        )
        .map_err(|_| UNAVAILABLE)
    }
}
