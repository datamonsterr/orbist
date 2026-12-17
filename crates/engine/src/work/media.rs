use std::{collections::BTreeMap, path::Path, time::Duration};

use orbist_domain::recovery::EffectOutcome;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_policy::{Operation, Permission};
use orbist_protocol::{MediaKind, PeerIdentity, Refusal, Timestamp};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    desktop::Journal,
    execution::{
        Admission, Authority, DeviceVault, ExternalService, Request, Scrubber, Vault, VaultError,
        commit, invoke, permit, policy_revision, record_usage,
    },
    journal,
};

use super::integrations::{
    Integration, IntegrationError, Reachable, configure_integration, enable_integration, offers,
};

const MEDIA_PREFIX: &str = "media/";
const MAX_RESPONSE_BYTES: u64 = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaProvider {
    pub kind: MediaKind,
    pub name: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub endpoint: String,
    pub enabled: bool,
    #[serde(default)]
    pub has_key: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("invalid media provider: {0}")]
    Invalid(&'static str),
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error(transparent)]
    Integration(#[from] IntegrationError),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
    #[error("failed to prepare secret scrubber")]
    Scrubber,
}

struct Local {
    identity: PeerIdentity,
    now: Timestamp,
}

impl Authority for Local {
    fn identity(&self) -> &PeerIdentity {
        orbist_trace::skip!("Pure accessor for the local authority identity");
        &self.identity
    }

    fn confirms(&self, peer: &PeerIdentity) -> Result<(), Refusal> {
        orbist_trace::skip!("Pure peer check against the local authority identity");
        if *peer == self.identity {
            Ok(())
        } else {
            Err(Refusal::ForeignTailnet)
        }
    }

    fn now(&self) -> Timestamp {
        orbist_trace::skip!("Pure accessor for the local authority clock");
        self.now
    }
}

fn kind_label(kind: MediaKind) -> &'static str {
    orbist_trace::skip!("Pure mapping from MediaKind to storage label");
    match kind {
        MediaKind::Search => "search",
        MediaKind::Image => "image",
    }
}

fn media_key(kind: MediaKind) -> String {
    orbist_trace::skip!("Pure storage key derivation for media provider");
    format!("{MEDIA_PREFIX}{}", kind_label(kind))
}

fn vault_key(kind: MediaKind, name: &str, endpoint: &str) -> String {
    use sha2::{Digest, Sha256};
    orbist_trace::skip!("Bind credentials to the exact provider name and endpoint");
    let id = Sha256::digest(json!([name, endpoint]).to_string().as_bytes());
    let hex = id.iter().fold(String::new(), |mut out, byte| {
        out.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        out.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
        out
    });
    format!("media-{}-{hex}", kind_label(kind))
}

fn validate_endpoint(raw: &str) -> Result<String, MediaError> {
    orbist_trace::skip!("Pure URL validation for media provider endpoints");
    let endpoint = raw.trim();
    if endpoint.is_empty() {
        return Ok(String::new());
    }
    if endpoint.contains(['@', '#', '?']) {
        return Err(MediaError::Invalid("endpoint URL is not allowed"));
    }
    let uri = endpoint
        .parse::<ureq::http::Uri>()
        .map_err(|_| MediaError::Invalid("endpoint must be a valid URL"))?;
    let host = uri
        .host()
        .ok_or(MediaError::Invalid("endpoint must include a host"))?;
    let allowed = match uri.scheme_str() {
        Some("https") => true,
        Some("http") => matches!(host, "127.0.0.1" | "localhost" | "[::1]"),
        _ => false,
    };
    if !allowed {
        return Err(MediaError::Invalid("endpoint must use https"));
    }
    Ok(endpoint.to_owned())
}

pub fn media_providers(home: &Coordinator) -> Result<Vec<MediaProvider>, ReplicaError> {
    orbist_trace::skip!("Read-only listing of configured media providers");
    journal::list(home, MEDIA_PREFIX)
}

pub fn media_provider(
    home: &Coordinator,
    kind: MediaKind,
) -> Result<Option<MediaProvider>, ReplicaError> {
    orbist_trace::skip!("Read-only lookup of a media provider");
    journal::get(home, &media_key(kind))
}

pub fn configure_media_provider(
    home: &mut Coordinator,
    data: &Path,
    kind: MediaKind,
    name: &str,
    model: &str,
    endpoint: &str,
    api_key: Option<&str>,
) -> Result<MediaProvider, MediaError> {
    let name = name.trim();
    if name.is_empty()
        || name.len() > 64
        || name.contains('/')
        || name.chars().any(char::is_control)
    {
        return Err(MediaError::Invalid("provider name is required"));
    }
    let endpoint = validate_endpoint(endpoint)?;
    let model = model.trim().to_owned();
    let secret_key = vault_key(kind, name, &endpoint);
    let vault = DeviceVault::new(data);
    let previous = media_provider(home, kind)?;
    if previous.as_ref().is_none_or(|p| p.name != name)
        && crate::desktop::integrations(home)?
            .iter()
            .any(|row| row.integration.name == name)
    {
        return Err(MediaError::Invalid("integration name already in use"));
    }
    let provided_key = api_key.map(str::trim).filter(|raw| !raw.is_empty());
    let has_key = if let Some(raw) = provided_key {
        vault.store(&secret_key, &SecretString::from(raw.to_owned()))?;
        true
    } else {
        previous
            .as_ref()
            .is_some_and(|p| p.has_key && p.name == name && p.endpoint == endpoint)
    };
    if let Some(old) = previous {
        if old.name != name {
            enable_integration(home, &old.name, false)?;
        }
        if old.has_key && (old.name != name || old.endpoint != endpoint) {
            vault.remove(&vault_key(kind, &old.name, &old.endpoint))?;
        }
    }

    let action = kind_label(kind);
    let integration = Integration {
        name: name.to_owned(),
        external: true,
        actions: vec![action.to_owned()],
        ..Integration::default()
    };
    configure_integration(home, &integration)?;
    permit(
        &mut Journal(home),
        &format!("{name}.{action}"),
        Permission::Allow,
    )?;

    let saved = MediaProvider {
        kind,
        name: name.to_owned(),
        model,
        endpoint,
        enabled: true,
        has_key,
    };
    let change = journal::put(media_key(kind), &saved)?;
    home.commit_with(None, &[change])?;
    orbist_trace::event!(
        "media.provider_configured",
        "kind": action,
        "provider": saved.name,
        "has_key": saved.has_key,
    );
    Ok(saved)
}

pub fn withdraw_media_provider(
    home: &mut Coordinator,
    data: &Path,
    kind: MediaKind,
) -> Result<(), MediaError> {
    let Some(mut provider) = media_provider(home, kind)? else {
        return Ok(());
    };
    let vault = DeviceVault::new(data);
    if provider.has_key {
        vault.remove(&vault_key(kind, &provider.name, &provider.endpoint))?;
    }
    match enable_integration(home, &provider.name, false) {
        Ok(()) | Err(IntegrationError::Disabled) => {}
        Err(error) => return Err(MediaError::Integration(error)),
    }
    provider.enabled = false;
    provider.has_key = false;
    let change = journal::put(media_key(kind), &provider)?;
    home.commit_with(None, &[change])?;
    orbist_trace::event!(
        "media.provider_withdrawn",
        "kind": kind_label(kind),
        "provider": provider.name,
    );
    Ok(())
}

struct HttpMediaService {
    endpoint: String,
    model: String,
    prompt: String,
    kind: MediaKind,
    api_key: Option<SecretString>,
}

impl Reachable for HttpMediaService {
    fn reachable(&self) -> bool {
        orbist_trace::skip!("Pure check of whether a media provider endpoint is configured");
        !self.endpoint.is_empty()
    }
}

impl ExternalService for HttpMediaService {
    fn invoke(&mut self, effect: &str, operation: &str) -> Option<String> {
        orbist_trace::skip!(
            "Performs an external media provider HTTP call without tracing payloads or credentials"
        );
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build()
            .into();
        let mut request = agent
            .post(&self.endpoint)
            .header("Content-Type", "application/json");
        if let Some(key) = &self.api_key {
            request = request.header("Authorization", format!("Bearer {}", key.expose_secret()));
        }
        let body = json!({
            "kind": kind_label(self.kind),
            "model": self.model,
            "prompt": self.prompt,
            "effect": effect,
            "operation": operation,
        })
        .to_string();
        let mut response = request.send(body.as_str()).ok()?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return None;
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_RESPONSE_BYTES)
            .read_to_vec()
            .ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn reconcile(&mut self, _effect: &str) -> (EffectOutcome, Option<String>) {
        orbist_trace::skip!("Stateless HTTP media providers cannot reconcile uncertain calls");
        (EffectOutcome::Uncertain, None)
    }
}

pub fn invoke_media_provider(
    home: &mut Coordinator,
    data: &Path,
    kind: MediaKind,
    effect: &str,
    prompt: &str,
) -> Result<String, MediaError> {
    orbist_trace::skip!(
        "Loads device vault credentials without tracing them and delegates to invoke_media_provider_with"
    );
    let provider = media_provider(home, kind)?
        .filter(|configured| configured.enabled)
        .ok_or(MediaError::Integration(IntegrationError::Disabled))?;
    let api_key = if provider.has_key {
        Some(
            DeviceVault::new(data)
                .load(&vault_key(kind, &provider.name, &provider.endpoint))?
                .ok_or(MediaError::Invalid("provider key unavailable"))?,
        )
    } else {
        None
    };
    let mut service = HttpMediaService {
        endpoint: provider.endpoint.clone(),
        model: provider.model.clone(),
        prompt: prompt.to_owned(),
        kind,
        api_key: api_key.clone(),
    };
    invoke_media_provider_with(home, &provider, api_key, &mut service, effect)
}

pub fn invoke_media_provider_with(
    home: &mut Coordinator,
    provider: &MediaProvider,
    api_key: Option<SecretString>,
    service: &mut (impl ExternalService + Reachable),
    effect: &str,
) -> Result<String, MediaError> {
    let action_name = kind_label(provider.kind);
    if media_provider(home, provider.kind)?.as_ref() != Some(provider)
        || !provider.enabled
        || !offers(home, &provider.name, action_name)?
    {
        return Err(MediaError::Integration(IntegrationError::Disabled));
    }
    if !service.reachable() {
        return Err(MediaError::Integration(IntegrationError::Unreachable));
    }
    let scrubber = Scrubber::new(api_key).map_err(|_| MediaError::Scrubber)?;
    let full_action = format!("{}.{action_name}", provider.name);
    let peer = home.identity().clone();
    let now = home.now();
    let local = Local {
        identity: peer.clone(),
        now,
    };
    let mut journal = Journal(home);
    let policy_rev = policy_revision(&journal, &full_action)?;
    let operation = Operation {
        actor: "worker".into(),
        project: "global".into(),
        task: "media".into(),
        attempt: "1".into(),
        step: effect.into(),
        pin: peer.node_key.0.clone(),
        selection: provider.name.clone(),
        action: full_action,
        command_revision: 1,
        inputs: BTreeMap::new(),
        data_version: "1".into(),
        scope: effect.into(),
        destination: provider.name.clone(),
        policy_revision: policy_rev,
        config_revision: 1,
        secrets: BTreeMap::new(),
    };
    let request = Request {
        effect,
        operation: &operation,
        peer: &peer,
        now: now.0,
    };
    let result = match commit(&mut journal, &local, &request).map_err(IntegrationError::from)? {
        Admission::Invoke(committed) => {
            invoke(&mut journal, service, committed).map_err(IntegrationError::from)?
        }
        Admission::Recorded(recorded) => recorded,
    };
    record_usage(&mut journal, &provider.name, effect, Some(1))?;
    let masked = scrubber.text(&result);
    orbist_trace::event!(
        "media.provider_invoked",
        "kind": action_name,
        "provider": provider.name,
    );
    Ok(masked.value().as_str().unwrap_or_default().to_owned())
}
