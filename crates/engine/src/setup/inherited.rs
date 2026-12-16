use super::{deployment, home};
use std::{collections::BTreeMap, fs, path::Path};

const APPROVED: &str = "approved-home";
const RECIPIENTS: &str = ".orbist/authorized-recipients.json";

pub fn approve(
    data: &Path,
    revision: &str,
    files: &home::Files,
    recipients: &[String],
) -> Result<serde_json::Value, String> {
    orbist_trace::event!("home.approve");
    let mut snapshot = files.clone();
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

fn approved(data: &Path, recipient: Option<&str>) -> Result<Option<home::Files>, String> {
    orbist_trace::skip!("Local deployment receipts contain private paths and device grants");
    let Some(mut inputs) = deployment::current(&data.join("deployments"), &data.join(APPROVED))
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
    Ok(Some(inputs))
}

pub fn shared(data: &Path, fingerprint: &str) -> Result<BTreeMap<String, String>, String> {
    orbist_trace::skip!("Never log approved configuration or recipient fingerprints");
    approved(data, Some(fingerprint))?
        .ok_or("no approved home")?
        .into_iter()
        .map(|(path, bytes)| {
            Ok((
                path,
                String::from_utf8(bytes).map_err(|_| "invalid asset encoding")?,
            ))
        })
        .collect()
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
    let Some(inputs) = approved(data, None)? else {
        return Ok(None);
    };
    let root = materialize(inputs)?;
    let plan = home::load(root.path(), target)?;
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
    let files = deployment::current(
        &data.join("deployments"),
        &data.join("logins").join(account),
    )
    .ok()??;
    let bank: orbist_system1::Bank = serde_json::from_slice(files.get(home::INDEX)?).ok()?;
    bank.validate().ok()?;
    Some(bank)
}
