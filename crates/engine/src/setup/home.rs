use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    io::Read,
    path::Path,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{ensure_inside_workspace, validate_relative_path};
use crate::inventory::sanitize::{VaultCatalog, contains_secret_pattern, is_secret_key};

mod render;
pub(crate) use render::INDEX;
pub use render::render;
#[cfg(test)]
mod tests;

pub type Files = BTreeMap<String, Vec<u8>>;
const LIMIT: u64 = 16 * 1024 * 1024;

type Values = BTreeMap<String, String>;
type Layers = BTreeMap<String, Layer>;

#[derive(Clone, Default)]
pub struct Target {
    pub platform: String,
    pub profile: String,
    pub device: String,
    pub account: String,
    pub project: String,
}

#[derive(Default, Clone, Serialize)]
pub struct Effective {
    pub revision: String,
    pub settings: Values,
    pub tools: Values,
    pub assets: Values,
    pub mcp: Values,
    pub hooks: Values,
    pub system1: bool,
    pub sources: Values,
    #[serde(skip)]
    pub files: Files,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Document {
    version: Option<u16>,
    include: Vec<String>,
    defaults: Layer,
    platform: Layers,
    profile: Layers,
    device: Layers,
    account: Layers,
    project: Layers,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Layer {
    settings: Values,
    tools: Values,
    assets: Values,
    mcp: Values,
    hooks: Values,
    system1: Option<bool>,
}

fn relative(name: &str) -> Result<(), String> {
    orbist_trace::skip!("Repository path validation can expose private filenames");
    if contains_secret_pattern(name, &VaultCatalog::default()) {
        return Err("private home path".into());
    }
    validate_relative_path(Path::new(name)).map_err(|_| "expected a relative home path")?;
    super::deployment::validate(name).map_err(|_| "private home path")?;
    if name.len() > 1024
        || name.split('/').any(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "oauth_creds.json" | "sessions" | "history.jsonl"
            )
        })
    {
        return Err("unsafe or private home path".into());
    }
    Ok(())
}

fn read(root: &Path, path: &str, budget: &mut u64) -> Result<String, String> {
    orbist_trace::skip!("Load records success without repository contents");
    relative(path)?;
    let path = ensure_inside_workspace(root, Path::new(path))
        .map_err(|_| "linked or inaccessible home path")?;
    if !path.is_file() {
        return Err("expected a regular home file".into());
    }
    let mut content = String::new();
    let size = fs::File::open(path)
        .and_then(|file| file.take(*budget + 1).read_to_string(&mut content))
        .map_err(|_| "expected a readable UTF-8 home file")?;
    *budget = budget
        .checked_sub(size as u64)
        .ok_or("home exceeds size limit")?;
    if content.contains('\0') {
        return Err("private or binary home content".into());
    }
    Ok(content)
}

fn document(text: &str, main: bool) -> Result<Document, String> {
    orbist_trace::skip!("TOML parser diagnostics may contain secrets");
    let mut value: toml::Table = toml::from_str(text).map_err(|_| "invalid home TOML")?;
    if value.get("version").and_then(toml::Value::as_integer) == Some(0) {
        value.remove("version");
        return Ok(Document {
            version: Some(1),
            defaults: value.try_into().map_err(|_| "invalid legacy home layer")?,
            ..Document::default()
        });
    }
    let doc: Document = value.try_into().map_err(|_| "invalid home schema")?;
    if doc.version.is_some_and(|v| v != 1)
        || (main && doc.version.is_none())
        || (!main && !doc.include.is_empty())
    {
        return Err("expected version 1 and includes only in the entrypoint".into());
    }
    Ok(doc)
}

fn identifier(name: &str) -> bool {
    orbist_trace::skip!("Lexical checks precede application of settings");
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn validate(layer: &Layer, assets: &mut BTreeSet<String>) -> Result<(), String> {
    orbist_trace::skip!("All layers are checked before selection to avoid partial validation");
    super::coding_tools::validate(&layer.tools)?;
    for key in layer.settings.keys() {
        if matches!(
            key.to_ascii_lowercase().as_str(),
            "notify"
                | "approval_policy"
                | "sandbox_mode"
                | "permissions"
                | "trust_level"
                | "hooks"
                | "mcp_servers"
                | "mcpservers"
                | "env"
                | "apikeyhelper"
        ) {
            return Err("privileges and executables cannot be granted through settings".into());
        }
    }
    for (key, value) in layer
        .settings
        .iter()
        .chain(&layer.tools)
        .chain(&layer.mcp)
        .chain(&layer.hooks)
    {
        if !identifier(key)
            || contains_secret_pattern(key, &VaultCatalog::default())
            || value.chars().any(char::is_control)
            || super::import::suspect(value)
            || (is_secret_key(key) && !value.strip_prefix("vault://").is_some_and(identifier))
        {
            return Err("invalid setting or literal credential".into());
        }
    }
    for command in layer.mcp.values().chain(layer.hooks.values()) {
        if !identifier(command) || !command.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            return Err("use a single installed executable name for MCP servers and hooks".into());
        }
    }
    for (destination, source) in &layer.assets {
        relative(destination)?;
        relative(source)?;
        assets.insert(source.clone());
    }
    Ok(())
}

impl Effective {
    fn merge(&mut self, layer: &Layer, source: &str) {
        orbist_trace::skip!("Effective configuration exposes attribution to the caller");
        for (name, input, output) in [
            ("settings", &layer.settings, &mut self.settings),
            ("tools", &layer.tools, &mut self.tools),
            ("assets", &layer.assets, &mut self.assets),
            ("mcp", &layer.mcp, &mut self.mcp),
            ("hooks", &layer.hooks, &mut self.hooks),
        ] {
            for (key, value) in input {
                output.insert(key.clone(), value.clone());
                self.sources.insert(format!("{name}.{key}"), source.into());
            }
        }
        if let Some(enabled) = layer.system1 {
            self.system1 = enabled;
            self.sources.insert("system1".into(), source.into());
        }
    }
}

pub fn load(root: &Path, target: &Target) -> Result<Effective, String> {
    orbist_trace::skip!("Capture validates all home inputs including unselected layers");
    capture(root, target).map(|(plan, _)| plan)
}

pub fn capture(root: &Path, target: &Target) -> Result<(Effective, Files), String> {
    orbist_trace::event!("home.load");
    let mut budget = LIMIT;
    let mut files = Files::new();
    let mut assets = BTreeSet::new();
    let entry = ".orbist/config.toml";
    let mut parse = |path: &str, main: bool| {
        orbist_trace::skip!("Input bytes stay private to the reviewed capture");
        let content = read(root, path, &mut budget)?;
        if content
            .lines()
            .filter_map(|line| line.split_once('#'))
            .any(|(_, comment)| super::import::suspect(comment))
        {
            return Err("private home comment".into());
        }
        let doc = document(&content, main)?;
        files.insert(path.into(), content.into_bytes());
        Ok::<_, String>(doc)
    };
    let main = parse(entry, true)?;
    let mut docs = Vec::new();
    let mut seen = BTreeSet::new();
    for name in &main.include {
        relative(name)?;
        if name == "config.toml" || !seen.insert(name) || seen.len() > 64 {
            return Err("duplicate, recursive or excessive home includes".into());
        }
        let path = format!(".orbist/{name}");
        let module = parse(&path, false)?;
        docs.push((path, module));
    }
    docs.push((entry.to_owned(), main));
    let mut plan = Effective::default();
    for (path, doc) in &docs {
        validate(&doc.defaults, &mut assets)?;
        plan.merge(&doc.defaults, &format!("{path}:defaults"));
    }
    for (scope, id) in [
        ("platform", &target.platform),
        ("profile", &target.profile),
        ("device", &target.device),
        ("account", &target.account),
        ("project", &target.project),
    ] {
        for (path, doc) in &docs {
            let group = match scope {
                "platform" => &doc.platform,
                "profile" => &doc.profile,
                "device" => &doc.device,
                "account" => &doc.account,
                _ => &doc.project,
            };
            for (name, layer) in group {
                if name.is_empty()
                    || name.chars().any(char::is_control)
                    || contains_secret_pattern(name, &VaultCatalog::default())
                {
                    return Err("invalid home selector".into());
                }
                validate(layer, &mut assets)?;
                if name == id {
                    plan.merge(layer, &format!("{path}:{scope}.{name}"));
                }
            }
        }
    }
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&plan).map_err(|_| "cannot encode home")?);
    for source in assets {
        if files.contains_key(&source) {
            return Err("home manifests cannot be account assets".into());
        }
        let content = read(root, &source, &mut budget)?;
        if super::import::suspect(&content) {
            return Err("private asset content".into());
        }
        files.insert(source, content.into_bytes());
    }
    let mut rendered = 0;
    for (destination, source) in &plan.assets {
        let content = &files[source];
        rendered += content.len() as u64;
        if rendered > LIMIT {
            return Err("expanded home exceeds size limit".into());
        }
        hash.update(Sha256::digest(content));
        plan.files.insert(destination.clone(), content.clone());
    }
    for byte in hash.finalize() {
        write!(plan.revision, "{byte:02x}").map_err(|_| "cannot encode revision")?;
    }
    Ok((plan, files))
}

#[must_use]
pub fn to_effective_settings(
    plan: &Effective,
    target: &Target,
    applied_revision: &str,
) -> Vec<orbist_protocol::fleet::EffectiveSettingView> {
    orbist_trace::skip!("Pure projection from resolved Orbist home layers to protocol settings");
    let target_label = if target.account.is_empty() {
        target.device.clone()
    } else {
        format!("{} · {}", target.device, target.account)
    };
    let pending = !applied_revision.is_empty() && applied_revision != plan.revision;
    let mut rows = Vec::new();
    for (prefix, map) in [
        ("settings", &plan.settings),
        ("tools", &plan.tools),
        ("assets", &plan.assets),
        ("mcp", &plan.mcp),
        ("hooks", &plan.hooks),
    ] {
        for (key, value) in map {
            let full = format!("{prefix}.{key}");
            let source = plan
                .sources
                .get(&full)
                .cloned()
                .unwrap_or_else(|| "defaults".to_owned());
            rows.push(orbist_protocol::fleet::EffectiveSettingView {
                key: full,
                value: value.clone(),
                source,
                target: target_label.clone(),
                policy_limit: None,
                desired_revision: plan.revision.clone(),
                applied_revision: applied_revision.to_owned(),
                pending,
                conflict: None,
            });
        }
    }
    rows
}
