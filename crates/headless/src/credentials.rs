use orbist_engine::{
    desktop,
    execution::{
        self, Custodian, Endpoint, EndpointProfile, Harness, Method, TaskVault, Vault,
        open_reviewed,
    },
};
use orbist_fleet::Coordinator;
use secrecy::{ExposeSecret, SecretString};

use std::{path::Path, sync::Arc, time::Duration};

const LOCKED: &str = "Unlock the system keyring or start Secret Service";
const FAILED: &str = "Could not connect to the models endpoint";

struct Models(Vec<String>);
impl Endpoint for Models {
    fn open(&mut self, address: &str, key: &SecretString) -> Result<(), String> {
        orbist_trace::skip!("Never report authorization headers, provider replies or URLs");
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(8)))
            .build()
            .into();
        let mut response = agent
            .get(format!("{address}/models"))
            .header("Authorization", format!("Bearer {}", key.expose_secret()))
            .call()
            .map_err(|_| FAILED.to_owned())?;
        if !response.status().is_success() {
            return Err(FAILED.to_owned());
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_vec()
            .map_err(|_| FAILED)?;
        if let Ok(listing) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some(models) = listing["data"].as_array()
        {
            self.0 = models
                .iter()
                .filter_map(|m| m["id"].as_str())
                .filter(|id| {
                    !id.is_empty()
                        && id.len() <= 128
                        && !id.starts_with('-')
                        && !id.contains(key.expose_secret())
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-._/:".contains(&b))
                })
                .take(256)
                .map(str::to_owned)
                .collect();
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
    let name = execution::pi_reference(base);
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
    let mut models = Models(Vec::new());
    open_reviewed(&mut models, &profile.review(), &profile, &secret).map_err(|_| FAILED)?;
    if supplied {
        Custodian::backed_by(vault)
            .keep(&name, secret)
            .map_err(|_| LOCKED)?;
        metadata(home, name.clone(), base.to_owned(), true)?;
    }
    if let Some(first) = models.0.first() {
        let mut journal = desktop::Journal(home);
        let listed: Vec<_> = models.0.iter().map(String::as_str).collect();
        execution::list_account_models(&mut journal, &name, &listed).map_err(|e| e.to_string())?;
        let previous = execution::pool_account(&journal, &name)
            .map_err(|e| e.to_string())?
            .metrics
            .remove("model");
        if previous.is_none_or(|model| !models.0.contains(&model)) {
            execution::set_account_metric(&mut journal, &name, "model", first)
                .map_err(|e| e.to_string())?;
        }
    }
    register_pi(home, name, Method::CustomEndpoint)
}

pub(crate) fn pi_key(
    home: &mut Coordinator,
    data: &Path,
    provider: &str,
    key: String,
) -> Result<(), String> {
    orbist_trace::event!("account.pi_key");
    if !matches!(provider, "Grok" | "OpenRouter" | "Kimi Code")
        || key.trim().is_empty()
        || key.contains(['\r', '\n'])
    {
        return Err("Choose a Pi provider and enter its API key".into());
    }
    let name = execution::pi_reference(provider);
    Custodian::backed_by(Arc::new(TaskVault::new(data, "Pi account")))
        .keep(&name, SecretString::from(key))
        .map_err(|_| LOCKED)?;
    metadata(home, name.clone(), provider.into(), true)?;
    register_pi(home, name, Method::Key)
}

struct VaultAccount(String, Method);
impl execution::Host for VaultAccount {
    fn probe(&mut self, _: Harness) -> Option<execution::Probe> {
        orbist_trace::skip!("The vault was checked before registering this Pi account");
        Some(execution::Probe {
            version: String::new(),
            methods: vec![self.1],
        })
    }
    fn authenticate(&mut self, _: Harness, _: Method) -> execution::Authentication {
        orbist_trace::skip!("Only a vault reference reaches account metadata");
        execution::Authentication::Identity(self.0.clone())
    }
}

fn register_pi(home: &mut Coordinator, name: String, method: Method) -> Result<(), String> {
    orbist_trace::skip!("connect records the masked account");
    let scrubber = execution::Scrubber::new(Vec::new()).map_err(|e| e.to_string())?;
    execution::connect(
        &mut desktop::Journal(home),
        &mut VaultAccount(name, method),
        &scrubber,
        Harness::Pi,
        method,
    )
    .map(drop)
    .map_err(|e| e.to_string())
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
