mod storage;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(super) use storage::validate;
use storage::{digest, directory, metadata, object, parent, regular, verified};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Snapshot {
    revision: String,
    files: BTreeMap<String, String>,
}

#[derive(Default, Serialize, Deserialize)]
struct History {
    #[serde(default)]
    sequence: u64,
    current: Snapshot,
    previous: Option<Snapshot>,
    paused: Option<String>,
    pending: Option<Snapshot>,
}

impl History {
    fn read(path: &Path) -> io::Result<Self> {
        orbist_trace::skip!("The per-account receipt is local and never sent to traces");
        if regular(path)? {
            Ok(serde_json::from_slice(&fs::read(path)?)?)
        } else {
            Ok(Self::default())
        }
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        orbist_trace::skip!("Durable per-account progress checkpoint");
        storage::write(path, &serde_json::to_vec(self)?, false)
    }
}

#[derive(Default)]
struct Plan {
    changes: Vec<String>,
    conflicts: Vec<String>,
}

fn observed(
    path: &Path,
    name: &str,
    objects: &Path,
    allowed: &[&str],
) -> io::Result<Option<String>> {
    orbist_trace::skip!("A local checksum protects concurrent standalone edits");
    directory(parent(path)?, false)?;
    let Some(meta) = metadata(path)? else {
        return Ok(None);
    };
    if meta.is_file() {
        return Ok(Some(digest(&fs::read(path)?)));
    }
    if meta.is_symlink() && storage::shareable(name) {
        let link = fs::read_link(path)?;
        for hash in allowed {
            if link == object(objects, hash)? {
                verified(&link, hash)?;
                return Ok(Some((*hash).into()));
            }
        }
    }
    Err(io::Error::other(
        "refusing unexpected account link or non-file",
    ))
}

fn plan(home: &Path, objects: &Path, history: &History, target: &Snapshot) -> io::Result<Plan> {
    orbist_trace::skip!("Only aggregate deployment counts may be traced");
    let mut plan = Plan::default();
    let mut names = BTreeSet::new();
    for snapshot in [
        Some(&history.current),
        history.pending.as_ref(),
        Some(target),
    ]
    .into_iter()
    .flatten()
    {
        names.extend(snapshot.files.keys());
    }
    let history_names = names.len();
    let folded: BTreeSet<_> = names.iter().map(|name| name.to_lowercase()).collect();
    for name in names {
        validate(name)?;
        let lower = name.to_lowercase();
        if folded.len() != history_names
            || lower
                .match_indices('/')
                .any(|(i, _)| folded.contains(&lower[..i]))
        {
            return Err(io::Error::other("conflicting deployment paths"));
        }
        let allowed: Vec<_> = [Some(&history.current), history.pending.as_ref()]
            .into_iter()
            .flatten()
            .filter_map(|s| s.files.get(name).map(String::as_str))
            .collect();
        let actual = observed(&home.join(name), name, objects, &allowed)?;
        if actual
            .as_deref()
            .is_some_and(|hash| !allowed.contains(&hash))
        {
            plan.conflicts.push(name.clone());
        } else if actual.as_ref() != target.files.get(name) {
            plan.changes.push(name.clone());
        }
    }
    Ok(plan)
}

fn cache(objects: &Path, target: &Snapshot, files: &BTreeMap<String, Vec<u8>>) -> io::Result<()> {
    orbist_trace::skip!("Validate every snapshot object before modifying account files");
    for (name, hash) in &target.files {
        let path = object(objects, hash)?;
        if !regular(&path)?
            && let Some(bytes) = files.get(name)
            && digest(bytes) == *hash
        {
            storage::write(&path, bytes, true)?;
        }
        verified(&path, hash)?;
    }
    Ok(())
}

fn commit(
    home: &Path,
    objects: &Path,
    receipt: &Path,
    history: &mut History,
    target: &Snapshot,
    plan: &Plan,
) -> io::Result<()> {
    orbist_trace::skip!("Reconciliation records success only after the final receipt");
    if !plan.conflicts.is_empty() {
        return Err(io::Error::other(
            "account contains unmanaged or edited files; inspect config doctor",
        ));
    }
    if history.current == *target && plan.changes.is_empty() && history.pending.is_none() {
        return Ok(());
    }
    if history.current != *target {
        let previous = history
            .sequence
            .max(u64::from(!history.current.revision.is_empty()));
        history.sequence = previous
            .checked_add(1)
            .ok_or_else(|| io::Error::other("deployment sequence exhausted"))?;
    }
    if history.pending.is_none() {
        history.pending = Some(target.clone());
        history.save(receipt)?;
    }
    for name in &plan.changes {
        let path = home.join(name);
        if let Some(hash) = target.files.get(name) {
            storage::install(&path, name, objects, hash)?;
        } else {
            fs::remove_file(path)?;
        }
    }
    if history.current != *target {
        if !history.current.revision.is_empty() {
            history.previous = Some(history.current.clone());
        }
        history.current = target.clone();
    }
    history.pending = None;
    history.save(receipt)
}

pub(super) fn current(store: &Path, home: &Path) -> io::Result<Option<(u64, super::home::Files)>> {
    orbist_trace::skip!("Verified snapshot read for managed account inheritance");
    let home = directory(home, false)?;
    let state = directory(&store.join("deploy"), false)?;
    let receipt = state.join(format!(
        "{}.json",
        digest(home.as_os_str().as_encoded_bytes())
    ));
    let history = History::read(&receipt)?;
    if history.current.revision.is_empty() {
        return Ok(None);
    }
    let objects = directory(&state.join("objects"), false)?;
    let mut files = BTreeMap::new();
    for (name, hash) in history.current.files {
        validate(&name)?;
        files.insert(name, verified(&object(&objects, &hash)?, &hash)?);
    }
    if history.pending.is_some() {
        return Err(io::Error::other("home approval interrupted"));
    }
    Ok(Some((history.sequence.max(1), files)))
}

pub(super) fn accept(
    data: &Path,
    peer: &str,
    snapshot: &super::inherited::Shared,
) -> io::Result<fs::File> {
    orbist_trace::skip!("Serializes one peer’s sequence check with the full apply operation");
    if peer.is_empty() || snapshot.sequence == 0 {
        return Err(io::Error::other("missing home identity or sequence"));
    }
    let folder = directory(
        &data.join("deployments/sync").join(digest(peer.as_bytes())),
        true,
    )?;
    let guard = storage::lock(&folder)?;
    let path = folder.join("accepted.json");
    let stamp = (
        snapshot.sequence,
        digest(&serde_json::to_vec(&snapshot.files)?),
    );
    if regular(&path)? {
        let last: (u64, String) = serde_json::from_slice(&fs::read(&path)?)?;
        if stamp == last {
            return Ok(guard);
        }
        if stamp.0 <= last.0 {
            return Err(io::Error::other("stale or conflicting home snapshot"));
        }
    }
    storage::write(&path, &serde_json::to_vec(&stamp)?, false)?;
    Ok(guard)
}

pub(super) fn approval_lock(store: &Path) -> io::Result<fs::File> {
    orbist_trace::skip!("Serializes reading and extending the approved home history");
    storage::lock(&directory(&store.join("approval"), true)?)
}

pub(super) fn input_revision(files: &super::home::Files) -> Result<String, String> {
    orbist_trace::skip!("Hash all approved inputs independently of the receiving account");
    let hashes: BTreeMap<_, _> = files
        .iter()
        .map(|(name, bytes)| (name, digest(bytes)))
        .collect();
    serde_json::to_vec(&hashes)
        .map(|bytes| digest(&bytes))
        .map_err(|e| e.to_string())
}

pub struct SyncGuard {
    _lock: fs::File,
    path: std::path::PathBuf,
    revision: String,
}

impl SyncGuard {
    pub fn check(
        store: &Path,
        mut lineage: Vec<String>,
        files: &super::home::Files,
        allow_rollback: bool,
    ) -> io::Result<Self> {
        orbist_trace::skip!("Hold the sync lock through provisioning and approval");
        let folder = directory(&store.join("sync"), true)?;
        let lock = storage::lock(&folder)?;
        let path = folder.join("applied.json");
        lineage.push(input_revision(files).map_err(io::Error::other)?);
        if lineage.iter().collect::<BTreeSet<_>>().len() != lineage.len() {
            return Err(io::Error::other("repeated revision in home history"));
        }
        let last: Option<String> = if regular(&path)? && !allow_rollback {
            Some(serde_json::from_slice(&fs::read(&path)?)?)
        } else {
            None
        };
        let mut revision = String::new();
        let mut accepted = last.is_none();
        for id in lineage {
            if id.len() != 64 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(io::Error::other("invalid home ancestor"));
            }
            revision.push_str(&id);
            revision = digest(revision.as_bytes());
            accepted |= last.as_ref() == Some(&revision);
        }
        if !accepted {
            return Err(io::Error::other(
                "refusing older or unrelated home revision; use config sync --once --allow-rollback to accept it",
            ));
        }
        Ok(Self {
            _lock: lock,
            path,
            revision,
        })
    }

    pub fn applied(&self) -> Result<(), String> {
        orbist_trace::skip!("Persist the accepted home revision after deployment");
        let bytes = serde_json::to_vec(&self.revision).map_err(|e| e.to_string())?;
        storage::write(&self.path, &bytes, false).map_err(|e| e.to_string())
    }
}

fn run(
    action: &str,
    store: &Path,
    home: &Path,
    revision: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> io::Result<Value> {
    orbist_trace::skip!("The public deployment boundary reports the reconciliation outcome");
    let mutate = match action {
        "apply" | "auto" | "repair" | "rollback" => true,
        "diff" | "doctor" => false,
        _ => return Err(io::Error::other("unknown deployment action")),
    };
    let home = directory(home, false)?;
    let state = directory(&store.join("deploy"), mutate)?;
    if home.starts_with(&state) || state.starts_with(&home) {
        return Err(io::Error::other("account home overlaps deployment state"));
    }
    let _lock = mutate.then(|| storage::lock(&state)).transpose()?;
    let objects = directory(&state.join("objects"), mutate)?;
    let receipt = state.join(format!(
        "{}.json",
        digest(home.as_os_str().as_encoded_bytes())
    ));
    let mut history = History::read(&receipt)?;
    let held = action == "auto" && history.paused.as_deref() == Some(revision);
    let target = match action {
        "auto" if held => history.current.clone(),
        "rollback" if history.pending.is_some() => history.current.clone(),
        "rollback" => history
            .previous
            .clone()
            .ok_or_else(|| io::Error::other("no previous snapshot"))?,
        "repair" if history.current.revision.is_empty() => {
            return Err(io::Error::other("no applied snapshot"));
        }
        "repair" => history.current.clone(),
        _ if revision.is_empty() => return Err(io::Error::other("missing desired revision")),
        _ => Snapshot {
            revision: revision.to_owned(),
            files: files
                .iter()
                .map(|(name, bytes)| (name.clone(), digest(bytes)))
                .collect(),
        },
    };
    if mutate && action != "rollback" && history.pending.as_ref().is_some_and(|s| *s != target) {
        return Err(io::Error::other(
            "resume interrupted deployment before changing revision",
        ));
    }
    let plan = plan(&home, &objects, &history, &target)?;
    if mutate {
        cache(&objects, &target, files)?;
        if action == "rollback" {
            history.paused = Some(
                history
                    .pending
                    .as_ref()
                    .unwrap_or(&history.current)
                    .revision
                    .clone(),
            );
        } else if !held
            && action != "repair"
            && history.paused.take().is_some()
            && history.current == target
        {
            history.save(&receipt)?;
        }
        commit(&home, &objects, &receipt, &mut history, &target, &plan)?;
    }
    let drift = !mutate
        && (!plan.changes.is_empty()
            || !plan.conflicts.is_empty()
            || history.current != target
            || history.pending.is_some());
    let status = if history.pending.is_some() {
        "interrupted"
    } else if !plan.conflicts.is_empty() {
        "review"
    } else if held {
        "rolled_back"
    } else if drift {
        "pending"
    } else {
        "applied"
    };
    Ok(json!({
        "desired_revision":target.revision,
        "applied_revision":history.current.revision,
        "can_rollback":history.pending.is_some() || history.previous.is_some(),
        "drift":drift,
        "status":status,
        "changes":plan.changes,
        "conflicts":plan.conflicts
    }))
}

pub fn reconcile(
    action: &str,
    store: &Path,
    account_home: &Path,
    revision: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<Value, String> {
    let result = run(action, store, account_home, revision, files);
    orbist_trace::event!("setup.deployment", "ok": result.is_ok());
    result.map_err(|error| error.to_string())
}
