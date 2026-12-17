use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use orbist_engine::{
    desktop,
    execution::{Custodian, Endpoint, EndpointProfile, TaskVault, Vault, open_reviewed},
};
use orbist_fleet::Coordinator;
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc, time::Duration};

const LOCKED: &str = "Unlock the system keyring or start Secret Service";
const FAILED: &str = "Could not connect to the models endpoint";

struct Models;
impl Endpoint for Models {
    fn open(&mut self, address: &str, key: &SecretString) -> Result<(), String> {
        orbist_trace::skip!("Never report authorization headers, provider replies or URLs");
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(8)))
            .build()
            .into();
        let response = agent
            .get(format!("{address}/models"))
            .header("Authorization", format!("Bearer {}", key.expose_secret()))
            .call()
            .map_err(|_| FAILED.to_owned())?;
        if !response.status().is_success() {
            return Err(FAILED.to_owned());
        }
        Ok(())
    }
}

pub(crate) fn endpoint(
    home: &mut Coordinator,
    data: &Path,
    base: &str,
    key: String,
) -> Result<(), String> {
    orbist_trace::event!("endpoint.connect");
    let base = base.trim().trim_end_matches('/');
    let uri = base
        .parse::<ureq::http::Uri>()
        .map_err(|_| "Invalid base URL")?;
    if uri.host().is_none()
        || base.contains(['@', '?', '#', '\\'])
        || (!key.is_empty() && base.contains(&key))
    {
        return Err("Use a base URL without credentials or query parameters".into());
    }
    let profile = EndpointProfile::at("Custom API", base).map_err(|e| e.to_string())?;
    let name = format!(
        "api-{}",
        URL_SAFE_NO_PAD.encode(Sha256::digest(base.as_bytes()))
    );
    let vault = Arc::new(TaskVault::new(data, "Custom API · GET models"));
    let supplied = !key.is_empty();
    let secret = if supplied {
        SecretString::from(key)
    } else {
        vault
            .load(&name)
            .map_err(|_| LOCKED)?
            .ok_or("Enter an API key")?
    };
    open_reviewed(&mut Models, &profile.review(), &profile, &secret).map_err(|_| FAILED)?;
    if supplied {
        Custodian::backed_by(vault)
            .keep(&name, secret)
            .map_err(|_| LOCKED)?;
        metadata(home, name, base.to_owned(), true)?;
    }
    Ok(())
}

pub(crate) fn store(
    home: &mut Coordinator,
    data: &Path,
    name: String,
    value: String,
) -> Result<(), String> {
    orbist_trace::event!("vault.store");
    if name.is_empty()
        || name.starts_with("api-")
        || name.len() > 120
        || value.trim().is_empty()
        || name.contains(&value)
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(
            "Choose a distinct credential name using letters, digits, dots, hyphens or underscores"
                .into(),
        );
    }
    Custodian::backed_by(Arc::new(TaskVault::new(data, "Settings")))
        .keep(&name, SecretString::from(value))
        .map_err(|_| LOCKED)?;
    metadata(home, name, "not in use".into(), false)
}

pub(crate) fn metadata(
    home: &mut Coordinator,
    name: String,
    use_note: String,
    protected: bool,
) -> Result<(), String> {
    orbist_trace::skip!("Credential labels and usage notes stay out of service traces");
    desktop::save_secret(
        home,
        &desktop::Secret {
            name,
            use_note,
            protected,
        },
    )
    .map_err(|_| "Could not save secret metadata".into())
}

pub(crate) fn check(data: &Path, name: &str) -> Result<(), String> {
    orbist_trace::event!("vault.check_child");
    if name.starts_with("api-") {
        return Err("Use the reviewed API destination".into());
    }
    let program = Path::new("/bin/sh");
    let args = ["-c", r#"test -n "$ORBIST_SECRET""#];
    let grant = orbist_engine::execution::ChildGrant {
        program,
        args: &args,
        variable: "ORBIST_SECRET",
        reference: name,
    };
    let output = grant
        .run(
            &TaskVault::new(data, "Check secret · /bin/sh test"),
            program,
            &args,
        )
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err("Secret check failed".into())
    }
}

pub(crate) fn remove(home: &mut Coordinator, data: &Path, name: &str) -> Result<(), String> {
    orbist_trace::event!("vault.remove");
    TaskVault::new(data, "Settings")
        .remove(name)
        .map_err(|_| LOCKED)?;
    desktop::remove_secret(home, name).map_err(|_| "Could not remove secret metadata".into())
}
