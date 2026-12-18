use super::{deployment, home};
use orbist_protocol::control::{SettingKey, SettingValue};
use std::{collections::BTreeMap, fs, path::Path};

const APPROVED: &str = "approved-home";
const ANCESTORS: &str = ".orbist/approved-ancestors.json";
const RECIPIENTS: &str = ".orbist/authorized-recipients.json";

pub fn approve(
    data: &Path,
    revision: &str,
    files: &home::Files,
    recipients: &[String],
) -> Result<serde_json::Value, String> {
    orbist_trace::event!("home.approve");
    let _lock = deployment::approval_lock(&data.join("deployments")).map_err(|e| e.to_string())?;
    let mut ancestors = Vec::new();
    if let Some((_, mut previous)) = approved(data, None)? {
        ancestors = take_ancestors(&mut previous)?;
        let parent = deployment::input_revision(&previous)?;
        if previous != *files {
            ancestors.push(parent);
            let next = deployment::input_revision(files)?;
            if let Some(index) = ancestors.iter().position(|id| id == &next) {
                ancestors.truncate(index);
            }
        }
    }
    let mut snapshot = files.clone();
    if snapshot
        .insert(
            ANCESTORS.into(),
            serde_json::to_vec(&ancestors).map_err(|e| e.to_string())?,
        )
        .is_some()
    {
        return Err("reserved home path".into());
    }
    if snapshot
        .insert(
            RECIPIENTS.into(),
            serde_json::to_vec(recipients).map_err(|e| e.to_string())?,
        )
        .is_some()
    {
        return Err("reserved home path".into());
    }
    deployment::reconcile(
        "apply",
        &data.join("deployments"),
        &data.join(APPROVED),
        revision,
        &snapshot,
    )
}

fn approved(data: &Path, recipient: Option<&str>) -> Result<Option<(u64, home::Files)>, String> {
    orbist_trace::skip!("Local deployment receipts contain private paths and device grants");
    let Some((sequence, mut inputs)) =
        deployment::current(&data.join("deployments"), &data.join(APPROVED))
            .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let grants = inputs.remove(RECIPIENTS).ok_or("missing home grants")?;
    if let Some(peer) = recipient {
        let peers: Vec<String> = serde_json::from_slice(&grants).map_err(|_| "invalid grants")?;
        if peer.is_empty() || !peers.iter().any(|id| id == peer) {
            return Err("home access denied".into());
        }
    }
    Ok(Some((sequence, inputs)))
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shared {
    pub sequence: u64,
    pub files: BTreeMap<String, String>,
}

pub fn shared(data: &Path, fingerprint: &str) -> Result<Shared, String> {
    orbist_trace::skip!("Never log approved configuration or recipient fingerprints");
    let (sequence, inputs) = approved(data, Some(fingerprint))?.ok_or("no approved home")?;
    let files = inputs
        .into_iter()
        .map(|(path, bytes)| {
            String::from_utf8(bytes)
                .map(|text| (path, text))
                .map_err(|_| "invalid asset encoding")
        })
        .collect::<Result<_, _>>()?;
    Ok(Shared { sequence, files })
}

pub fn receive<T>(
    data: &Path,
    peer: &str,
    snapshot: Shared,
    apply: impl FnOnce(&Path, Vec<String>) -> Result<T, String>,
) -> Result<T, String> {
    orbist_trace::skip!("Refuse replay before evaluating tools or changing managed accounts");
    let _guard = deployment::accept(data, peer, &snapshot).map_err(|e| e.to_string())?;
    let (root, ancestors) = unpack(
        snapshot
            .files
            .into_iter()
            .map(|(name, text)| (name, text.into_bytes()))
            .collect(),
    )?;
    apply(root.path(), ancestors)
}

fn take_ancestors(files: &mut home::Files) -> Result<Vec<String>, String> {
    orbist_trace::skip!("Legacy snapshots have no approval history");
    match files.remove(ANCESTORS) {
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| "invalid home history".into()),
        None => Ok(Vec::new()),
    }
}

pub fn unpack(mut files: home::Files) -> Result<(tempfile::TempDir, Vec<String>), String> {
    orbist_trace::skip!("Extract approval history before materializing private inputs");
    let ancestors = take_ancestors(&mut files)?;
    Ok((materialize(files)?, ancestors))
}

pub fn materialize(inputs: home::Files) -> Result<tempfile::TempDir, String> {
    orbist_trace::skip!("Temporary private inputs are validated again by the home loader");
    let root = tempfile::tempdir().map_err(|e| e.to_string())?;
    for (name, bytes) in inputs {
        deployment::validate(&name).map_err(|_| "invalid snapshot path")?;
        let file = root.path().join(name);
        fs::create_dir_all(file.parent().ok_or("invalid snapshot path")?)
            .and_then(|()| fs::File::create_new(file))
            .and_then(|mut f| std::io::Write::write_all(&mut f, &bytes))
            .map_err(|e| e.to_string())?;
    }
    Ok(root)
}

pub fn inspect(
    data: &Path,
    target: &home::Target,
    harness: &str,
    action: &str,
) -> Result<Option<serde_json::Value>, String> {
    orbist_trace::skip!("Only configured homes generate a deployment event");
    let Some((_, mut inputs)) = approved(data, None)? else {
        return Ok(None);
    };
    inputs.remove(ANCESTORS);
    let root = materialize(inputs)?;
    let mut plan = home::load(root.path(), target)?;
    if crate::desktop::installed_setting(data, SettingKey::Mcp)? == Some(SettingValue::Disabled) {
        plan.mcp.clear();
    }
    let files = home::render(&plan, harness)?;
    if target.account.contains('/') || deployment::validate(&target.account).is_err() {
        return Err("invalid account".into());
    }
    deployment::reconcile(
        action,
        &data.join("deployments"),
        &data.join("logins").join(&target.account),
        &plan.revision,
        &files,
    )
    .map(Some)
}

pub fn prepare(data: &Path, target: &home::Target, harness: &str) -> Result<(), String> {
    orbist_trace::skip!("Account preparation records any resulting deployment");
    inspect(data, target, harness, "auto").map(|_| ())
}

pub(crate) fn bank(data: &Path, account: &str) -> Option<orbist_system1::Bank> {
    orbist_trace::skip!("Only verified metadata is available for prompt routing");
    if account.contains('/') || deployment::validate(account).is_err() {
        return None;
    }
    let (_, files) = deployment::current(
        &data.join("deployments"),
        &data.join("logins").join(account),
    )
    .ok()??;
    let bank: orbist_system1::Bank = serde_json::from_slice(files.get(home::INDEX)?).ok()?;
    bank.validate().ok()?;
    Some(bank)
}
