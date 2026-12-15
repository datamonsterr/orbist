use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{InventoryError, ItemId, SanitizedValue, Scope};

pub(super) const ALLOWED_ENV_VARS: &[&str] = &[
    "EDITOR",
    "VISUAL",
    "SHELL",
    "LANG",
    "LC_ALL",
    "TZ",
    "TERM",
    "COLORTERM",
    "RUSTUP_TOOLCHAIN",
    "CARGO_HOME",
    "GOPATH",
    "NODE_ENV",
    "PYENV_VERSION",
    "HOMEBREW_PREFIX",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
];

const SECRET_KEY_HINTS: &[&str] = &[
    "TOKEN", "SECRET", "KEY", "PASS", "PWD", "CRED", "AUTH", "COOKIE", "SESSION", "PRIVATE",
    "CERT", "DSN", "BEARER", "PAT", "PEM",
];

const SECRET_VALUE_PREFIXES: &[&str] = &[
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "sk-",
    "sk_live_",
    "sk_test_",
    "AKIA",
    "ASIA",
    "xoxb-",
    "xoxp-",
    "AIza",
    "glpat-",
    "npm_",
    "Bearer ",
    "Basic ",
];

const RAW_HISTORY_FILES: &[&str] = &[
    ".bash_history",
    ".zsh_history",
    ".fish_history",
    ".python_history",
    ".node_repl_history",
    "ConsoleHost_history.txt",
];

const ALLOWED_GITCONFIG_ENTRIES: &[(&str, &str)] = &[
    ("user", "name"),
    ("user", "email"),
    ("init", "defaultbranch"),
    ("core", "editor"),
    ("core", "autocrlf"),
    ("pull", "rebase"),
    ("push", "default"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OmissionReason {
    NotAllowlisted,
    SecretDetected,
    AmbiguousContent,
    RawHistoryExcluded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmittedEntry {
    pub scope: Scope,
    pub key: String,
    pub reason: OmissionReason,
}

#[derive(Debug, Default, Clone)]
pub struct VaultCatalog {
    entries: Vec<(String, SecretString)>,
}

impl VaultCatalog {
    pub fn register(&mut self, reference: impl Into<String>, secret: SecretString) {
        let reference = reference.into();
        if !reference.is_empty() && !secret.expose_secret().is_empty() {
            self.entries.push((reference, secret));
        }
    }

    #[must_use]
    pub fn lookup_exact(&self, raw: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(_, secret)| secret.expose_secret() == raw)
            .map(|(reference, _)| reference.as_str())
    }

    #[must_use]
    pub fn contains_registered_secret(&self, text: &str) -> bool {
        self.entries.iter().any(|(_, secret)| {
            let raw = secret.expose_secret();
            !raw.is_empty() && text.contains(raw)
        })
    }
}

#[must_use]
pub fn is_secret_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    SECRET_KEY_HINTS.iter().any(|hint| upper.contains(hint))
}

#[must_use]
pub fn contains_secret_pattern(text: &str, vault: &VaultCatalog) -> bool {
    if contains_direct_secret(text, vault) {
        return true;
    }
    if let Some(decoded) = percent_decode(text)
        && decoded != text
        && contains_direct_secret(&decoded, vault)
    {
        return true;
    }
    for token in split_tokens(text) {
        if let Some(decoded) = decode_base64_utf8(token)
            && contains_direct_secret(&decoded, vault)
        {
            return true;
        }
        if let Some(decoded) = decode_hex_utf8(token)
            && contains_direct_secret(&decoded, vault)
        {
            return true;
        }
    }
    false
}

fn contains_direct_secret(text: &str, vault: &VaultCatalog) -> bool {
    if vault.contains_registered_secret(text) {
        return true;
    }
    if text.contains("-----BEGIN ") && text.contains("PRIVATE KEY-----") {
        return true;
    }
    if text.contains("-----BEGIN CERTIFICATE-----")
        || text.contains("-----BEGIN PGP PRIVATE KEY BLOCK-----")
    {
        return true;
    }
    if contains_credential_url(text) {
        return true;
    }
    if SECRET_VALUE_PREFIXES
        .iter()
        .any(|prefix| text.contains(prefix))
    {
        return true;
    }
    if looks_like_jwt(text) {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    for marker in [
        "password=",
        "passwd=",
        "token=",
        "secret=",
        "api_key=",
        "apikey=",
    ] {
        if lower.contains(marker) {
            return true;
        }
    }
    false
}

fn contains_credential_url(text: &str) -> bool {
    let mut rest = text;
    while let Some(idx) = rest.find("://") {
        let after = &rest[idx + 3..];
        let authority_end = after
            .find(['/', '?', '#', ' ', '\t', '\r', '\n', '"', '\''])
            .unwrap_or(after.len());
        let authority = &after[..authority_end];
        if authority.contains('@') {
            return true;
        }
        rest = after;
    }
    false
}

fn looks_like_jwt(text: &str) -> bool {
    for token in split_tokens(text) {
        let parts: Vec<&str> = token.split('.').collect();
        if parts.len() == 3
            && parts[0].starts_with("eyJ")
            && parts[1].starts_with("eyJ")
            && parts.iter().all(|part| part.len() >= 8)
        {
            return true;
        }
    }
    false
}

fn split_tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | '{' | '}' | '[' | ']')
    })
    .filter(|token| !token.is_empty())
}

fn decode_base64_utf8(token: &str) -> Option<String> {
    if token.len() < 12 {
        return None;
    }
    let bytes = STANDARD
        .decode(token)
        .or_else(|_| STANDARD_NO_PAD.decode(token))
        .or_else(|_| URL_SAFE.decode(token))
        .or_else(|_| URL_SAFE_NO_PAD.decode(token))
        .ok()?;
    String::from_utf8(bytes).ok()
}

fn decode_hex_utf8(token: &str) -> Option<String> {
    if token.len() < 16
        || !token.len().is_multiple_of(2)
        || !token.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let mut out = Vec::with_capacity(token.len() / 2);
    let bytes = token.as_bytes();
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &str) -> Option<String> {
    if !input.contains('%') {
        return None;
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

pub fn sanitize_value_checked(
    value: &SanitizedValue,
    vault: &VaultCatalog,
) -> Result<(), InventoryError> {
    match value {
        SanitizedValue::Text(text) => {
            if !plain(text)
                || text.contains('\n')
                || text.contains('\r')
                || contains_secret_pattern(text, vault)
            {
                return Err(InventoryError::SecretDetected);
            }
            Ok(())
        }
        SanitizedValue::VaultRef(reference) => {
            if !reference.strip_prefix("vault://").is_some_and(|path| {
                path.split('/')
                    .all(|part| plain(part) && part != ".." && part != ".")
            }) || reference.len() <= 8
                || contains_secret_pattern(reference, vault)
            {
                return Err(InventoryError::SecretDetected);
            }
            Ok(())
        }
        SanitizedValue::Fields(map) => {
            for (k, v) in map {
                if !plain(k) || contains_secret_pattern(k, vault) {
                    return Err(InventoryError::SecretDetected);
                }
                sanitize_value_checked(v, vault)?;
            }
            Ok(())
        }
        SanitizedValue::List(items) => {
            for item in items {
                sanitize_value_checked(item, vault)?;
            }
            Ok(())
        }
    }
}

pub fn sanitize_variable(
    name: &str,
    raw_value: &str,
    vault: &VaultCatalog,
) -> Result<SanitizedValue, OmissionReason> {
    if let Some(reference) = vault.lookup_exact(raw_value) {
        return Ok(SanitizedValue::VaultRef(reference.to_owned()));
    }
    if is_secret_key(name) {
        return Err(OmissionReason::SecretDetected);
    }
    if !ALLOWED_ENV_VARS.contains(&name) {
        return Err(OmissionReason::NotAllowlisted);
    }
    if !plain(raw_value)
        || raw_value.contains('\n')
        || raw_value.contains('\r')
        || contains_secret_pattern(raw_value, vault)
    {
        return Err(OmissionReason::SecretDetected);
    }
    Ok(SanitizedValue::Text(raw_value.to_owned()))
}

pub fn sanitize_dotfile(
    raw_path: &str,
    content: &str,
    vault: &VaultCatalog,
) -> Result<(String, SanitizedValue), OmissionReason> {
    if !plain(raw_path) {
        return Err(OmissionReason::AmbiguousContent);
    }
    let normalized = raw_path.to_owned();
    let file_name = normalized.rsplit('/').next().unwrap_or(&normalized);

    if RAW_HISTORY_FILES.contains(&file_name) || file_name.ends_with("_history") {
        return Err(OmissionReason::RawHistoryExcluded);
    }

    if file_name == ".gitconfig" || file_name == "gitconfig" {
        let fields = parse_gitconfig(content, vault);
        if fields.is_empty() {
            return Err(OmissionReason::AmbiguousContent);
        }
        return Ok((normalized, SanitizedValue::Fields(fields)));
    }

    if file_name == "settings.json" {
        let parsed: Value =
            serde_json::from_str(content).map_err(|_| OmissionReason::AmbiguousContent)?;
        let sanitized =
            sanitize_json_value(&parsed, vault).ok_or(OmissionReason::AmbiguousContent)?;
        return Ok((normalized, sanitized));
    }

    Err(OmissionReason::AmbiguousContent)
}

pub(super) fn plain(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.contains(['/', '\u{005c}', ':', '~'])
        && !value.chars().any(char::is_control)
}

fn parse_gitconfig(content: &str, vault: &VaultCatalog) -> BTreeMap<String, SanitizedValue> {
    let mut out = BTreeMap::new();
    let mut section = String::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let inner = line[1..line.len() - 1].trim();
            let base = inner.split_whitespace().next().unwrap_or("");
            section = base.to_ascii_lowercase();
            continue;
        }
        if let Some((raw_key, raw_val)) = line.split_once('=') {
            let key = raw_key.trim().to_ascii_lowercase();
            let val = raw_val.trim();
            if !ALLOWED_GITCONFIG_ENTRIES.contains(&(section.as_str(), key.as_str())) {
                continue;
            }
            if let Some(reference) = vault.lookup_exact(val) {
                out.insert(
                    format!("{section}.{key}"),
                    SanitizedValue::VaultRef(reference.to_owned()),
                );
            } else if plain(val) && !contains_secret_pattern(val, vault) {
                out.insert(
                    format!("{section}.{key}"),
                    SanitizedValue::Text(val.to_owned()),
                );
            }
        }
    }
    out
}

fn sanitize_json_value(value: &Value, vault: &VaultCatalog) -> Option<SanitizedValue> {
    match value {
        Value::String(text) => {
            if let Some(reference) = vault.lookup_exact(text) {
                return Some(SanitizedValue::VaultRef(reference.to_owned()));
            }
            if !plain(text)
                || text.contains('\n')
                || text.contains('\r')
                || contains_secret_pattern(text, vault)
            {
                return None;
            }
            Some(SanitizedValue::Text(text.clone()))
        }
        Value::Bool(flag) => Some(SanitizedValue::Text(flag.to_string())),
        Value::Number(num) => {
            let rendered = num.to_string();
            if contains_secret_pattern(&rendered, vault) {
                return None;
            }
            Some(SanitizedValue::Text(rendered))
        }
        Value::Array(items) => {
            let sanitized: Vec<SanitizedValue> = items
                .iter()
                .filter_map(|item| sanitize_json_value(item, vault))
                .collect();
            Some(SanitizedValue::List(sanitized))
        }
        Value::Object(map) => {
            let mut out = BTreeMap::new();
            for (key, item) in map {
                if !allowed_setting(key) || contains_secret_pattern(key, vault) {
                    continue;
                }
                if is_secret_key(key) {
                    if let Value::String(raw) = item
                        && let Some(reference) = vault.lookup_exact(raw)
                    {
                        out.insert(key.clone(), SanitizedValue::VaultRef(reference.to_owned()));
                    }
                    continue;
                }
                if let Some(sanitized) = sanitize_json_value(item, vault) {
                    out.insert(key.clone(), sanitized);
                }
            }
            Some(SanitizedValue::Fields(out))
        }
        Value::Null => None,
    }
}

pub fn sanitize_package(
    manager: &str,
    name: &str,
    version: &str,
    vault: &VaultCatalog,
) -> Result<(ItemId, SanitizedValue), OmissionReason> {
    for part in [manager, name, version] {
        if !plain(part)
            || part.is_empty()
            || part.contains('\n')
            || part.contains('\r')
            || contains_secret_pattern(part, vault)
        {
            return Err(OmissionReason::SecretDetected);
        }
    }
    let key = format!("{manager}:{name}");
    let mut fields = BTreeMap::new();
    fields.insert(
        "manager".to_owned(),
        SanitizedValue::Text(manager.to_owned()),
    );
    fields.insert("name".to_owned(), SanitizedValue::Text(name.to_owned()));
    fields.insert(
        "version".to_owned(),
        SanitizedValue::Text(version.to_owned()),
    );
    Ok((
        ItemId::new(Scope::Packages, key),
        SanitizedValue::Fields(fields),
    ))
}

pub fn sanitize_resources(
    os: &str,
    arch: &str,
    cpu_cores: u32,
    memory_mb: u64,
    disk_free_mb: u64,
    vault: &VaultCatalog,
) -> Result<(ItemId, SanitizedValue), OmissionReason> {
    if !plain(os)
        || !plain(arch)
        || os.is_empty()
        || arch.is_empty()
        || contains_secret_pattern(os, vault)
        || contains_secret_pattern(arch, vault)
    {
        return Err(OmissionReason::SecretDetected);
    }
    let mut fields = BTreeMap::new();
    fields.insert("os".to_owned(), SanitizedValue::Text(os.to_owned()));
    fields.insert("arch".to_owned(), SanitizedValue::Text(arch.to_owned()));
    fields.insert(
        "cpu_cores".to_owned(),
        SanitizedValue::Text(cpu_cores.to_string()),
    );
    fields.insert(
        "memory_mb".to_owned(),
        SanitizedValue::Text(memory_mb.to_string()),
    );
    fields.insert(
        "disk_free_mb".to_owned(),
        SanitizedValue::Text(disk_free_mb.to_string()),
    );
    Ok((
        ItemId::new(Scope::Resources, "host"),
        SanitizedValue::Fields(fields),
    ))
}

fn allowed_setting(key: &str) -> bool {
    matches!(
        key,
        "theme"
            | "editor"
            | "fontSize"
            | "tabSize"
            | "formatOnSave"
            | "nested"
            | "token"
            | "apiKey"
    )
}

fn settings_safe(value: &SanitizedValue) -> bool {
    match value {
        SanitizedValue::Fields(map) => map.iter().all(|(key, v)| {
            allowed_setting(key)
                && (!is_secret_key(key) || matches!(v, SanitizedValue::VaultRef(_)))
                && settings_safe(v)
        }),
        SanitizedValue::List(list) => list.iter().all(settings_safe),
        _ => true,
    }
}

pub(super) fn validate_item(
    id: &ItemId,
    value: &SanitizedValue,
    vault: &VaultCatalog,
) -> Result<(), InventoryError> {
    sanitize_value_checked(value, vault)?;
    let key = id.key.as_str();
    let permitted = match (id.scope, value) {
        (Scope::Variables, SanitizedValue::Text(text)) => {
            sanitize_variable(key, text, vault).is_ok_and(|v| v == *value)
        }
        (Scope::Variables, SanitizedValue::VaultRef(_)) => {
            plain(key) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        }
        (Scope::Dotfiles, SanitizedValue::Fields(fields))
            if matches!(key, ".gitconfig" | "gitconfig") =>
        {
            fields.iter().all(|(field, v)| {
                field
                    .split_once('.')
                    .is_some_and(|entry| ALLOWED_GITCONFIG_ENTRIES.contains(&entry))
                    && matches!(v, SanitizedValue::Text(_) | SanitizedValue::VaultRef(_))
            })
        }
        (Scope::Dotfiles, SanitizedValue::Fields(_)) => {
            key == "settings.json" && settings_safe(value)
        }
        (Scope::Packages, SanitizedValue::Fields(fields)) => {
            key.split_once(':').is_some_and(|(manager, name)| {
                fields.len() == 3
                    && matches!(fields.get("manager"),Some(SanitizedValue::Text(m)) if m==manager)
                    && matches!(fields.get("name"),Some(SanitizedValue::Text(n)) if n==name)
                    && matches!(fields.get("version"), Some(SanitizedValue::Text(_)))
            })
        }
        (Scope::Resources, SanitizedValue::Fields(fields)) => {
            key == "host"
                && fields.iter().all(|(k, v)| {
                    matches!(
                        k.as_str(),
                        "os" | "arch" | "memory_mb" | "disk_free_mb" | "cpu_cores"
                    ) && matches!(v, SanitizedValue::Text(_))
                })
        }
        _ => false,
    };
    permitted
        .then_some(())
        .ok_or(InventoryError::SecretDetected)
}
