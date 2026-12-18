use super::{CloudView, Reply, Result, Runtime, recovery::Unlocked};
use orbist_cloud::{
    Custody, Destination, HighWater, Id, Ledger, Pin, PrivateKey, Provider, Reason, Recipient,
    Service, Store,
};
use orbist_engine::{
    execution::Scrubber,
    inventory::{
        DeviceId, HostMachine, MachineAdapter, MachineScanner, VaultCatalog, home_directory,
    },
    personal_cloud::{Choice, Confirmed, Side as MergeSide, Sync, SyncPolicy},
};
use orbist_mobile::outbox::{Authority, Challenge, Grants, Outbox};
use orbist_protocol::cloud::{Category, ConflictResolution, ConflictView, Side, SyncConflicts};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub(super) const DIR: &str = "personal-cloud";
const WORKSPACE: &str = "personal-cloud";
const LOCAL: &str = "local";

pub struct Vault {
    base: PathBuf,
    device: PrivateKey,
}

pub struct KitRequest(Id);

impl KitRequest {
    fn spend(self, pending: &mut std::collections::BTreeSet<Id>) -> bool {
        pending.remove(&self.0)
    }
}

pub struct KitConsent {
    pub kept_offline: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Member {
    pub(super) id: Id,
    pub(super) name: String,
    pub(super) recipient: Recipient,
}

fn custody_error(reason: Reason) -> io::Error {
    io::Error::other(format!("personal cloud custody: {reason}"))
}

fn private_directory(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub(super) fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn random_id() -> std::result::Result<Id, Reason> {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).map_err(|_| Reason::Unavailable)?;
    Id::new(u64::from_be_bytes(bytes) >> 1)
}

impl Vault {
    fn path(&self, name: &str) -> PathBuf {
        self.base.join(name)
    }

    pub(super) fn marks(&self) -> std::result::Result<HighWater, Reason> {
        HighWater::open(&self.path("marks"))
    }

    pub(super) fn device(&self) -> std::result::Result<PrivateKey, Reason> {
        PrivateKey::from_vault(&self.device.offline_kit()[..])
    }

    pub(super) fn restore_path(&self) -> PathBuf {
        self.path("restored-workspace")
    }

    pub(super) fn phones(&self) -> PathBuf {
        self.path("phones")
    }

    pub(super) fn save_custody(&self, keys: &Custody) -> io::Result<()> {
        write_private(&self.path("custody.pin"), &keys.pin().encode())?;
        write_private(
            &self.path("custody.vault"),
            &keys.vault_record().map_err(custody_error)?,
        )
    }

    pub(super) fn save_authority(&self, authority: &Authority) -> io::Result<()> {
        write_private(
            &self.path("authority.json"),
            &serde_json::to_vec(authority).map_err(io::Error::other)?,
        )
    }

    pub(super) fn save_challenges(
        &self,
        challenges: &BTreeMap<Id, (Id, Challenge)>,
    ) -> io::Result<()> {
        let saved = challenges
            .iter()
            .map(|(id, (device, challenge))| (*id, *device, challenge))
            .collect::<Vec<_>>();
        write_private(
            &self.path("challenges.json"),
            &serde_json::to_vec(&saved).map_err(io::Error::other)?,
        )
    }

    pub(super) fn save_members(&self, members: &[Member]) -> io::Result<()> {
        write_private(
            &self.path("members.json"),
            &serde_json::to_vec(members).map_err(io::Error::other)?,
        )
    }
}

fn device_key(base: &Path) -> io::Result<PrivateKey> {
    let path = base.join("device.key");
    if let Some(bytes) = read_optional(&path)? {
        return PrivateKey::from_vault(&bytes).map_err(custody_error);
    }
    let key = PrivateKey::generate();
    write_private(&path, &key.offline_kit()[..])?;
    Ok(key)
}

const KIT: &str = "account-kit.sealed";

fn custody(vault: &Vault, device: &PrivateKey) -> io::Result<Custody> {
    let stored = read_optional(&vault.path("custody.vault"))?;
    if let Some(bytes) = stored {
        let pin = read_optional(&vault.path("custody.pin"))?
            .ok_or_else(|| custody_error(Reason::Corrupt))?;
        let keys = Custody::from_vault(Pin::decode(&pin).map_err(custody_error)?, &bytes)
            .map_err(custody_error)?;
        if keys.migrating() {
            vault.save_custody(&keys)?;
        }
        return Ok(keys);
    }
    let kit = PrivateKey::generate();
    let mut keys = Custody::new(Id::default(), kit.public());
    keys.authorize_writer(device.public())
        .map_err(custody_error)?;
    let sealed = keys
        .protect_local(&kit.offline_kit()[..])
        .map_err(custody_error)?;
    write_private(&vault.path(KIT), &sealed)?;
    vault.save_custody(&keys)?;
    Ok(keys)
}

fn store(path: &Path, destination: Destination, workspace: Id) -> io::Result<Store> {
    if !path.exists() {
        let partial = path.with_extension("partial");
        match std::fs::remove_file(&partial) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        drop(Store::create(&partial, destination, workspace).map_err(custody_error)?);
        std::fs::rename(&partial, path)?;
    }
    Store::open(path, destination, workspace).map_err(custody_error)
}

fn authority(vault: &Vault) -> io::Result<Authority> {
    if let Some(bytes) = read_optional(&vault.path("authority.json"))? {
        return serde_json::from_slice(&bytes).map_err(io::Error::other);
    }
    let mut authority = Authority::new(WORKSPACE, 1).map_err(io::Error::other)?;
    authority
        .enroll(
            LOCAL,
            Grants {
                manage_devices: true,
                approve_any: true,
                ..Grants::default()
            },
        )
        .map_err(io::Error::other)?;
    vault.save_authority(&authority)?;
    Ok(authority)
}

fn challenges(vault: &Vault) -> io::Result<BTreeMap<Id, (Id, Challenge)>> {
    let saved: Vec<(Id, Id, Challenge)> = read_optional(&vault.path("challenges.json"))?
        .map_or_else(|| Ok(Vec::new()), |b| serde_json::from_slice(&b))
        .map_err(io::Error::other)?;
    Ok(saved
        .into_iter()
        .map(|(id, device, challenge)| (id, (device, challenge)))
        .collect())
}

fn fetch_then_merge(
    sync: &mut Sync,
    keys: &Custody,
    proof: &PrivateKey,
    store: &Store,
    now: u64,
) -> std::result::Result<bool, Reason> {
    let Some((id, bytes)) = store.latest_copy()? else {
        return Ok(false);
    };
    if keys.pin().revision(&bytes)? <= sync.base() {
        return Ok(false);
    }
    if sync.status().pending == 0 {
        sync.observe(keys, (id, &bytes), now)?;
        return Ok(false);
    }
    let base = sync.base_copy().and_then(|id| store.read(id).ok());
    Ok(!sync
        .rebase(keys, proof, base.as_deref(), (id, &bytes))?
        .is_empty())
}

fn members(vault: &Vault) -> io::Result<Vec<Member>> {
    read_optional(&vault.path("members.json"))?
        .map_or_else(|| Ok(Vec::new()), |b| serde_json::from_slice(&b))
        .map_err(io::Error::other)
}

impl Runtime {
    pub fn open(directory: &Path) -> io::Result<Self> {
        orbist_trace::skip!(
            "Runtime::open is a storage helper and its caller records the resulting transition"
        );
        let base = directory.join(DIR);
        private_directory(&base)?;
        let device = device_key(&base)?;
        let vault = Vault { base, device };
        let device = vault.device().map_err(custody_error)?;
        let mut keys = custody(&vault, &device)?;
        let local = Destination::default();
        let workspace = keys.pin().workspace;
        let state = vault.path("sync.state");
        let mut sync = if state.exists() {
            Sync::resume_saved(&keys, &state, SyncPolicy::default()).map_err(custody_error)?
        } else {
            Sync::new(local, workspace)
        };
        if keys.migrating() {
            keys.retire_legacy();
            vault.save_custody(&keys)?;
        }
        sync.guard(vault.marks().map_err(custody_error)?);
        let source = store(&vault.path("local.store"), local, workspace)?;
        let authority = authority(&vault)?;
        let epoch = authority.epoch();
        let challenges = challenges(&vault)?;
        let mut runtime = Self {
            login: super::oidc::open(directory),
            challenges,
            providers: vec![(Service::default(), source)],
            ledger: Some(Ledger::open(&vault.path("managed.ledger")).map_err(custody_error)?),
            relay_registry: Some(
                orbist_cloud::RelayRegistry::open(&vault.path("relay.sqlite"))
                    .map_err(custody_error)?,
            ),
            mobile: Some((authority, epoch)),
            sync: Some((sync, keys, state)),
            ..Self::default()
        };
        runtime.register(&vault.base, workspace);
        runtime.inventory = host_inventory();
        runtime.reopen_phones(&vault)?;
        runtime.vault = Some(vault);
        if runtime
            .sync
            .as_ref()
            .is_some_and(|(sync, _, _)| sync.status().destination == local)
        {
            runtime.unlock_latest().map_err(custody_error)?;
        } else {
            let _recovery = runtime.unlock_latest();
        }
        Ok(runtime)
    }

    fn reopen_phones(&mut self, vault: &Vault) -> io::Result<()> {
        let Some((_, keys, _)) = &self.sync else {
            return Ok(());
        };
        for member in members(vault)? {
            let folder = vault.phones().join(&member.name);
            private_directory(&folder)?;
            let key = keys.derive(&format!("outbox:{}", member.name));
            let outbox =
                Outbox::open(&folder, WORKSPACE, &member.name, &key).map_err(io::Error::other)?;
            self.phones.insert(member.id, outbox);
            self.mobile_devices.insert(member.id, member.name.clone());
            self.members.push(member);
        }
        Ok(())
    }

    pub fn request_kit_export(&mut self) -> Result<KitRequest> {
        let (Some(vault), Some(_)) = (&self.vault, &self.sync) else {
            return Err("No account kit on this device");
        };
        if !vault.path(KIT).exists() {
            return Err("No account kit on this device");
        }
        let id = random_id().map_err(|_| "Cannot prepare the export")?;
        self.kit_requests.insert(id);
        Ok(KitRequest(id))
    }

    pub fn export_account_kit(
        &mut self,
        request: KitRequest,
        consent: &KitConsent,
    ) -> Result<zeroize::Zeroizing<[u8; 32]>> {
        if !request.spend(&mut self.kit_requests) {
            return Err("Request an export first");
        }
        if !consent.kept_offline {
            return Err("Confirm the kit will be kept offline");
        }
        let (Some(vault), Some((_, keys, _))) = (&self.vault, &self.sync) else {
            return Err("No account kit on this device");
        };
        let sealed = read_optional(&vault.path(KIT))
            .map_err(|_| "Cannot read the account kit")?
            .ok_or("No account kit on this device")?;
        let bytes = keys
            .read_local(&sealed)
            .map_err(|_| "Cannot unlock the account kit")?;
        let kit: [u8; 32] = bytes
            .as_slice()
            .try_into()
            .map_err(|_| "Account kit is damaged")?;
        Ok(zeroize::Zeroizing::new(kit))
    }

    pub fn retire_account_kit(&mut self, consent: &KitConsent) -> Result<()> {
        if !consent.kept_offline {
            return Err("Confirm the kit is stored offline first");
        }
        let vault = self.vault.as_ref().ok_or("No account kit on this device")?;
        match fs::remove_file(vault.path(KIT)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("Cannot remove the account kit"),
        }
    }

    pub(super) fn unlock_latest(&mut self) -> std::result::Result<(), Reason> {
        orbist_trace::skip!("Recovery follows the authenticated sync destination");
        let (Some(vault), Some((sync, keys, _))) = (&self.vault, &self.sync) else {
            return Ok(());
        };
        let Some((revision, time)) = sync.last() else {
            return Ok(());
        };
        let destination = sync.status().destination;
        let store = &self.provider(destination).ok_or(Reason::Unavailable)?.1;
        let Some((_, bytes)) = store.latest_copy()? else {
            return Ok(());
        };
        let pin = keys.pin();
        let proof = vault.device()?;
        let copy = Confirmed::verified(pin, &proof, revision, time, &bytes)?;
        self.recovery = Some(Unlocked::guarded(
            pin,
            proof,
            copy,
            destination.instance,
            vault.restore_path(),
            vault.marks()?,
        )?);
        Ok(())
    }

    pub(super) fn snapshot(view: &CloudView) -> Vec<(Category, Value)> {
        let mut source = vec![
            (
                Category::Preferences,
                json!({"name":"personal-cloud","enabled":true}),
            ),
            (
                Category::Policies,
                json!({"name":"sync-retention","scope":view.sync.policy.retention.to_string(),"enabled":true}),
            ),
        ];
        if let Some(issuer) = view.identity.issuer {
            let name = format!("{issuer:?}").to_lowercase();
            source.push((
                Category::AccountReferences,
                json!({"name":name,"issuer":name}),
            ));
        }
        source
    }

    pub(super) fn retry_sync(&mut self, view: &mut CloudView) -> Result<Reply> {
        orbist_trace::skip!("Sync result recorded after provider settlement");
        if super::migration::active(view) {
            return Err("Finish migration before syncing");
        }
        let production = self.vault.is_some();
        let now = crate::view::millis() / 1000;
        let (sync, keys, path) = self
            .sync
            .as_mut()
            .ok_or("Unlock the vault before retrying sync")?;
        if sync.status().destination != view.sync.destination {
            return Err("No pending changes to retry");
        }
        sync.policy.excluded.clone_from(&view.sync.policy.excluded);
        sync.policy.edits = view.sync.policy.edits.map(|d| (view.workspace, d));
        if sync.status().pending == 0 {
            if !production {
                return Err("No pending changes to retry");
            }
            let operation = random_id().map_err(|_| "Cannot prepare a copy")?;
            let scrub = Scrubber::new([]).map_err(|_| "Cannot prepare a copy")?;
            sync.stage(keys, operation, &Self::snapshot(view), &scrub)
                .map_err(|_| "Nothing is eligible to sync")?;
        }
        let (provider, store) = self
            .providers
            .iter()
            .find(|(p, _)| p.destination() == view.sync.destination)
            .ok_or("Reconnect the sync provider")?;
        if let Some(vault) = &self.vault {
            let proof = vault.device().map_err(|_| "Cannot read the device key")?;
            let held = fetch_then_merge(sync, keys, &proof, store, now)
                .map_err(|_| "Cannot merge the remote copy")?;
            if held {
                sync.save(keys, path)
                    .map_err(|_| "Cannot save sync receipt")?;
                let state = sync.status();
                view.sync.pending = state.pending;
                view.sync.last = state.last;
                view.sync.stalled = state.stalled;
                view.sync.retry_at = state.retry_at;
                return Ok(Reply::Sync(view.sync.clone()));
            }
        }
        let ledger = self.ledger.as_ref();
        let reserved = sync.pending_bytes().map_or(Ok(None), |bytes| {
            super::account::reserve_copy(ledger, view, bytes)
        });
        let result = match reserved {
            Ok(_) => sync.retry(keys, provider, store, now),
            Err(_) => Err(Reason::Full(orbist_cloud::Resource::Storage)),
        };
        if let Ok(reserved) = reserved {
            super::account::settle_copy(ledger, store, reserved, result.is_ok());
        }
        self.settle_sync(view, result)
    }

    fn settle_sync(
        &mut self,
        view: &mut CloudView,
        result: std::result::Result<(), Reason>,
    ) -> Result<Reply> {
        let (sync, keys, path) = self
            .sync
            .as_mut()
            .ok_or("Unlock the vault before retrying sync")?;
        sync.save(keys, path)
            .map_err(|_| "Cannot save sync receipt")?;
        let state = sync.status();
        view.sync.pending = state.pending;
        view.sync.last = state.last;
        view.sync.stalled = result.err();
        view.sync.retry_at = state.retry_at;
        if result.is_ok() {
            self.unlock_latest()
                .map_err(|_| "Copy saved, but recovery could not be prepared")?;
        }
        Ok(Reply::Sync(view.sync.clone()))
    }

    pub(super) fn sync_conflicts(&self, view: &CloudView) -> Result<Reply> {
        let (sync, keys, _) = self
            .sync
            .as_ref()
            .ok_or("Unlock the vault before resolving")?;
        let remote = self
            .providers
            .first()
            .and_then(|(_, store)| store.latest_copy().ok().flatten())
            .and_then(|(_, bytes)| keys.pin().revision(&bytes).ok());
        Ok(Reply::SyncConflicts(SyncConflicts {
            version: view.version,
            workspace: view.workspace,
            revision: view.revision,
            remote,
            conflicts: sync
                .conflicts()
                .into_iter()
                .map(|c| ConflictView {
                    category: c.category,
                    field: c.field,
                    ours: c.ours,
                    theirs: c.theirs,
                })
                .collect(),
        }))
    }

    pub(super) fn resolve_conflicts(
        &mut self,
        view: &mut CloudView,
        resolution: &ConflictResolution,
    ) -> Result<Reply> {
        const STALE: &str = "Review the current conflicts and choose again";
        let now = crate::view::millis() / 1000;
        let vault = self
            .vault
            .as_ref()
            .ok_or("Unlock the vault before resolving")?;
        let proof = vault.device().map_err(|_| "Cannot read the device key")?;
        let (sync, keys, _) = self
            .sync
            .as_mut()
            .ok_or("Unlock the vault before resolving")?;
        let (provider, store) = self
            .providers
            .iter()
            .find(|(p, _)| p.destination() == view.sync.destination)
            .ok_or("Reconnect the sync provider")?;
        if sync.conflicts().is_empty() {
            return Err("No conflicts to resolve");
        }
        let (id, bytes) = store
            .latest_copy()
            .ok()
            .flatten()
            .ok_or("Reconnect the sync provider")?;
        let base = sync.base_copy().and_then(|id| store.read(id).ok());
        let choices: Vec<Choice> = resolution
            .choices
            .iter()
            .map(|c| Choice {
                category: c.category,
                field: c.field.clone(),
                side: match c.side {
                    Side::Ours => MergeSide::Ours,
                    Side::Theirs => MergeSide::Theirs,
                },
            })
            .collect();
        sync.resolve(keys, &proof, base.as_deref(), (id, &bytes), &choices)
            .map_err(|_| STALE)?;
        let result = sync.retry(keys, provider, store, now);
        self.settle_sync(view, result)
    }

    pub(crate) fn auto_sync(&mut self, home: &mut orbist_fleet::Coordinator) {
        let now = crate::view::millis() / 1000;
        let due = self
            .sync
            .as_ref()
            .is_some_and(|(sync, _, _)| self.vault.is_some() && sync.due(now));
        if !due {
            return;
        }
        let Ok(mut view) = self.read(home) else {
            return;
        };
        if let Err(reason) = self.retry_sync(&mut view) {
            eprintln!("Sync paused. {reason}");
        }
    }
}

fn host_inventory() -> Option<(MachineScanner, Box<dyn MachineAdapter + Send>)> {
    let home = home_directory()?;
    let device = DeviceId::new("local").ok()?;
    Some((
        MachineScanner::new(device, VaultCatalog::default()),
        Box::new(HostMachine::current(home)),
    ))
}
