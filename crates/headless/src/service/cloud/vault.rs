use super::{CloudView, Reply, Result, Runtime, recovery::Unlocked};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use orbist_cloud::{
    Custody, Destination, HighWater, Id, Ledger, Pin, PrivateKey, Provider, ProviderKind, Reason,
    Recipient, Service, Store,
};
use orbist_engine::{
    execution::Scrubber,
    inventory::{
        DeviceId, HostMachine, MachineAdapter, MachineScanner, VaultCatalog, home_directory,
    },
    personal_cloud::{Choice, Confirmed, Side as MergeSide, Sync, SyncPolicy},
};
use orbist_mobile::outbox::{Authority, Challenge, Grants, Outbox};
use orbist_protocol::cloud::{
    Category, ConflictResolution, ConflictView, Side, SyncConflicts, UnlockMethod, UnlockRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub(super) const DIR: &str = "personal-cloud";
const WORKSPACE: &str = "personal-cloud";
const LOCAL: &str = "local";

pub struct Vault {
    base: PathBuf,
    device: PrivateKey,
}

pub struct KitRequest(pub(super) Id);

impl KitRequest {
    pub(super) fn spend(self, pending: &mut std::collections::BTreeSet<Id>) -> bool {
        orbist_trace::skip!("Spends a single-use kit export token without logging secrets");
        pending.remove(&self.0)
    }
}

pub struct LockedWorkspace {
    pub pin: Pin,
    pub revision: u64,
    pub confirmed_at: u64,
    pub sealed: Vec<u8>,
    pub destination: Id,
    pub restore_path: PathBuf,
    pub isolated: bool,
}

pub struct KitConsent {
    pub kept_offline: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Member {
    pub(super) id: Id,
    pub(super) name: String,
    pub(super) recipient: Recipient,
    #[serde(default)]
    pub(super) revoked: bool,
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
    pub(super) fn has_account_kit(&self) -> bool {
        orbist_trace::skip!("Checks whether a sealed account kit exists on disk");
        self.path(KIT).exists()
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        orbist_trace::skip!("Pure path join helper under the personal cloud directory");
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
    orbist_trace::skip!("Merge inputs include private workspace data and device keys");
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
    let base = sync.base_copy().map(|id| store.read(id)).transpose()?;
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
        runtime.inventory = host_inventory();
        runtime.reopen_phones(&vault)?;
        runtime.vault = Some(vault);
        if runtime
            .sync
            .as_ref()
            .is_some_and(|(sync, _, _)| sync.status().destination == local)
        {
            runtime.unlock_latest().map_err(custody_error)?;
        }
        Ok(runtime)
    }

    fn reopen_phones(&mut self, vault: &Vault) -> io::Result<()> {
        let Some((_, keys, _)) = &self.sync else {
            return Ok(());
        };
        orbist_trace::skip!("Reopens private outboxes only for enrolled devices");
        for member in members(vault)? {
            if member.revoked {
                self.members.push(member);
                continue;
            }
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

    pub(super) fn decode_kit(raw: &str) -> Result<Zeroizing<[u8; 32]>> {
        orbist_trace::skip!("Decodes an offline recovery kit without recording key material");
        let trimmed = raw.trim();
        let encoded = trimmed.strip_prefix("orbist-kit-v1:").unwrap_or(trimmed);
        let decoded = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(encoded)
                .map_err(|_| "Invalid recovery kit")?,
        );
        let bytes: [u8; 32] = decoded
            .as_slice()
            .try_into()
            .map_err(|_| "Invalid recovery kit")?;
        Ok(Zeroizing::new(bytes))
    }

    pub(super) fn encode_kit(kit: &[u8; 32]) -> Zeroizing<String> {
        orbist_trace::skip!("Formats an offline recovery kit without recording key material");
        Zeroizing::new(format!("orbist-kit-v1:{}", URL_SAFE_NO_PAD.encode(kit)))
    }

    pub(super) fn unlock_workspace(
        &mut self,
        view: &mut CloudView,
        request: &UnlockRequest,
    ) -> Result<Reply> {
        orbist_trace::skip!("Dispatches workspace unlock without tracing recovery material");
        match &request.method {
            UnlockMethod::AccountKit(raw) => {
                self.unlock_with_account_kit(view, request.workspace, raw)
            }
            UnlockMethod::WorkspaceKit(raw) => {
                self.unlock_with_workspace_kit(view, request.workspace, raw)
            }
            UnlockMethod::DeviceApproval(approval) => {
                self.unlock_with_device_approval(view, request.workspace, approval)
            }
        }
    }

    fn unlock_with_account_kit(
        &mut self,
        view: &mut CloudView,
        workspace: Id,
        raw: &str,
    ) -> Result<Reply> {
        orbist_trace::skip!("Unlocks account-scoped workspaces without tracing recovery material");
        let bytes = Self::decode_kit(raw)?;
        let proof = PrivateKey::from_vault(&bytes[..]).map_err(|_| "Invalid recovery kit")?;
        if workspace == Id::default() {
            let locked = std::mem::take(&mut view.identity.locked);
            if locked.is_empty() {
                return Err("No locked workspaces to unlock");
            }
            let mut unlocked_any = false;
            let mut still_locked = Vec::new();
            for ws in locked {
                let is_isolated = self
                    .locked_workspaces
                    .get(&ws)
                    .is_some_and(|entry| entry.isolated);
                if !is_isolated && self.try_unlock_with_key(ws, &proof).is_ok() {
                    if !view.unlocked_workspaces.contains(&ws) {
                        view.unlocked_workspaces.push(ws);
                    }
                    unlocked_any = true;
                } else {
                    still_locked.push(ws);
                }
            }
            view.identity.locked = still_locked;
            if !unlocked_any {
                return Err("Recovery kit did not match any locked workspace");
            }
            orbist_trace::event!(
                "cloud.workspaces_unlocked",
                "unlocked": view.unlocked_workspaces.len(),
                "remaining": view.identity.locked.len()
            );
            return Ok(Reply::Identity(view.identity.clone()));
        }
        if !view.identity.locked.contains(&workspace) {
            return Err("Workspace is not locked");
        }
        if self
            .locked_workspaces
            .get(&workspace)
            .is_some_and(|entry| entry.isolated)
        {
            return Err("Isolated workspace requires its own workspace recovery kit");
        }
        self.try_unlock_with_key(workspace, &proof)?;
        view.identity.locked.retain(|id| *id != workspace);
        if !view.unlocked_workspaces.contains(&workspace) {
            view.unlocked_workspaces.push(workspace);
        }
        orbist_trace::event!(
            "cloud.workspace_unlocked",
            "workspace": workspace.get(),
            "method": "account_kit"
        );
        Ok(Reply::Identity(view.identity.clone()))
    }

    fn unlock_with_workspace_kit(
        &mut self,
        view: &mut CloudView,
        workspace: Id,
        raw: &str,
    ) -> Result<Reply> {
        orbist_trace::skip!("Unlocks one workspace with its kit without tracing recovery material");
        if !view.identity.locked.contains(&workspace) {
            return Err("Workspace is not locked");
        }
        let bytes = Self::decode_kit(raw)?;
        let proof = PrivateKey::from_vault(&bytes[..]).map_err(|_| "Invalid recovery kit")?;
        self.try_unlock_with_key(workspace, &proof)?;
        view.identity.locked.retain(|id| *id != workspace);
        if !view.unlocked_workspaces.contains(&workspace) {
            view.unlocked_workspaces.push(workspace);
        }
        orbist_trace::event!(
            "cloud.workspace_unlocked",
            "workspace": workspace.get(),
            "method": "workspace_kit"
        );
        Ok(Reply::Identity(view.identity.clone()))
    }

    fn unlock_with_device_approval(
        &mut self,
        view: &mut CloudView,
        workspace: Id,
        approval: &orbist_protocol::cloud::DeviceApproval,
    ) -> Result<Reply> {
        orbist_trace::skip!("Unlocks a workspace via trusted device approval");
        if !view.identity.locked.contains(&workspace) {
            return Err("Workspace is not locked");
        }
        let (device, challenge) = self
            .challenges
            .get(&approval.challenge)
            .ok_or("Recheck the paired device and current grants")?;
        if *device != approval.device {
            return Err("Recheck the paired device and current grants");
        }
        let (authority, _) = self
            .mobile
            .as_mut()
            .ok_or("Recheck the paired device and current grants")?;
        let member = self
            .members
            .iter()
            .find(|m| m.id == approval.device)
            .ok_or("Device is not trusted")?;
        let now = crate::view::millis() / 1000;
        let challenge = challenge.clone();
        authority
            .approve(&member.name, &challenge, true, now)
            .map_err(|_| "Device approval expired or unauthorized")?;
        if let Some(vault) = &self.vault {
            vault.save_authority(authority).ok();
        }
        self.challenges.remove(&approval.challenge);
        if let Some(vault) = &self.vault {
            vault.save_challenges(&self.challenges).ok();
        }
        if let Some(locked) = self.locked_workspaces.get(&workspace)
            && let Some(vault) = &self.vault
            && let Ok(device_key) = vault.device()
            && let Ok(copy) = Confirmed::verified(
                locked.pin,
                &device_key,
                locked.revision,
                locked.confirmed_at,
                &locked.sealed,
            )
            && let Ok(unlocked) = Unlocked::guarded(
                locked.pin,
                device_key,
                copy,
                locked.destination,
                locked.restore_path.clone(),
                vault.marks().map_err(|_| "Cannot open high-water mark")?,
            )
        {
            self.unlocked_recoveries.insert(workspace, unlocked);
        }
        view.identity.locked.retain(|id| *id != workspace);
        if !view.unlocked_workspaces.contains(&workspace) {
            view.unlocked_workspaces.push(workspace);
        }
        orbist_trace::event!(
            "cloud.workspace_unlocked",
            "workspace": workspace.get(),
            "method": "device_approval"
        );
        Ok(Reply::Identity(view.identity.clone()))
    }

    fn try_unlock_with_key(&mut self, workspace: Id, proof: &PrivateKey) -> Result<()> {
        orbist_trace::skip!("Verifies a recovery kit against sealed workspace data");
        let locked = self
            .locked_workspaces
            .get(&workspace)
            .ok_or("Connect a provider with this workspace's sealed copy to unlock")?;
        let copy = Confirmed::verified(
            locked.pin,
            proof,
            locked.revision,
            locked.confirmed_at,
            &locked.sealed,
        )
        .map_err(|_| "Recovery kit did not match this workspace")?;
        let copy_proof =
            PrivateKey::from_vault(&proof.offline_kit()[..]).map_err(|_| "Invalid recovery kit")?;
        let unlocked = if let Some(vault) = &self.vault {
            Unlocked::guarded(
                locked.pin,
                copy_proof,
                copy,
                locked.destination,
                locked.restore_path.clone(),
                vault.marks().map_err(|_| "Cannot open high-water mark")?,
            )
        } else {
            Unlocked::new(
                locked.pin,
                copy_proof,
                copy,
                locked.destination,
                locked.restore_path.clone(),
            )
        }
        .map_err(|_| "Cannot prepare workspace recovery")?;
        self.unlocked_recoveries.insert(workspace, unlocked);
        Ok(())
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
        orbist_trace::skip!("Builds scrubbed sync snapshot from current CloudView policy");
        let mut source = vec![
            (
                Category::Preferences,
                json!({"name":"personal-cloud","enabled":true}),
            ),
            (Category::Tools, json!({"name":"tools","enabled":true})),
            (
                Category::Instructions,
                json!({"name":"instructions","enabled":true}),
            ),
            (Category::Skills, json!({"name":"skills","enabled":true})),
            (Category::Mcp, json!({"name":"mcp","enabled":true})),
            (
                Category::Projects,
                json!({"name":"projects","enabled":true}),
            ),
            (
                Category::Policies,
                json!({"name":"sync-retention","scope":view.sync.policy.retention.to_string(),"enabled":true}),
            ),
            (
                Category::History,
                json!({"name":"history","summary":"synced","time":1}),
            ),
            (Category::Checkpoints, json!({"objective":"workspace-sync"})),
            (Category::Usage, json!({"name":"usage","tokens":0})),
        ];
        if let Some(issuer) = view.identity.issuer {
            let name = format!("{issuer:?}").to_lowercase();
            source.push((
                Category::AccountReferences,
                json!({"name":name,"issuer":name}),
            ));
        }
        if view.sync.policy.edits == Some(view.sync.destination) {
            source.push((
                Category::RawEdits,
                json!({"name":"uncommitted-edits","enabled":true}),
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
        sync.policy.network = view.network;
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
        if view.sync.destination.kind != ProviderKind::Local
            && let Err(blocked) = view.network.send(view.sync.destination.kind, || Ok(()))
        {
            orbist_trace::event!(
                "network.blocked",
                "surface": "provider",
                "mode": format!("{:?}", view.network).to_lowercase()
            );
            return self.settle_sync(view, Err(blocked));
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
        if result.is_ok() {
            store
                .retain_verified(view.sync.policy.retention as usize)
                .ok();
        }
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
        orbist_trace::skip!("Conflict previews include private workspace data");
        let (sync, keys, _) = self
            .sync
            .as_ref()
            .ok_or("Unlock the vault before resolving")?;
        let remote = self
            .provider(view.sync.destination)
            .filter(|_| {
                view.sync.destination.kind == ProviderKind::Local
                    || view
                        .network
                        .send(view.sync.destination.kind, || Ok(()))
                        .is_ok()
            })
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
        if view.sync.destination.kind != ProviderKind::Local
            && view
                .network
                .send(view.sync.destination.kind, || Ok(()))
                .is_err()
        {
            orbist_trace::event!(
                "network.blocked",
                "surface": "provider",
                "mode": format!("{:?}", view.network).to_lowercase()
            );
            return Err(if view.network == orbist_cloud::NetworkMode::Offline {
                "Offline mode blocks network providers"
            } else {
                "Privacy mode disables Orbist-operated services"
            });
        }
        let vault = self
            .vault
            .as_ref()
            .ok_or("Unlock the vault before resolving")?;
        let proof = vault.device().map_err(|_| "Cannot read the device key")?;
        let (sync, keys, _) = self
            .sync
            .as_mut()
            .ok_or("Unlock the vault before resolving")?;
        sync.policy.network = view.network;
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
        let base = sync
            .base_copy()
            .map(|id| store.read(id))
            .transpose()
            .map_err(|_| STALE)?;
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
        if result.is_ok() {
            store
                .retain_verified(view.sync.policy.retention as usize)
                .ok();
        }
        self.settle_sync(view, result)
    }

    pub(crate) fn auto_sync(&mut self, home: &mut orbist_fleet::Coordinator) {
        orbist_trace::skip!("Sync runs record their own outcome");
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
            orbist_trace::err!("Sync paused. {reason}");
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
