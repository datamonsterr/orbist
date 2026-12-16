use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::Path,
    process::Command,
};

use serde_json::{Value, json};

use crate::inventory::{VaultCatalog, sanitize::contains_secret_pattern};

#[cfg(test)]
mod tests;

const WARNING: &str = "Local settings and skills may contain private data or instructions. Review the selection before importing. Credentials, runtime state and links are excluded. Review files again before publishing.";
const GIT_ROOTS: &[&str] = &[
    "manifest",
    "manifest.json",
    "manifest.toml",
    "manifests",
    "templates.toml",
    "skills.toml",
    "tools.toml",
    "config",
    "templates",
    "skills",
    "scripts",
    "bin",
    "lib",
    "components",
    "setup.sh",
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
];
const NATIVE: &[(&str, &str, &str)] = &[
    ("codex", ".codex/config.toml", ".codex/skills"),
    ("claude", ".claude/settings.json", ".claude/skills"),
    (
        "agy",
        ".gemini/antigravity-cli/settings.json",
        ".gemini/skills",
    ),
    ("pi", ".pi/agent/settings.json", ".pi/agent/skills"),
];

#[derive(Default)]
struct Selection {
    files: BTreeMap<String, String>,
    assets: BTreeMap<String, String>,
    profiles: BTreeMap<String, Value>,
    omitted: usize,
    tracked: Option<BTreeSet<String>>,
    bytes: usize,
}

pub(super) fn suspect(text: &str) -> bool {
    orbist_trace::skip!("Secret screening must not record content");
    if text.contains('\0') || contains_secret_pattern(text, &VaultCatalog::default()) {
        return true;
    }
    let compact: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\''))
        .collect::<String>()
        .to_ascii_lowercase();
    [
        "token",
        "secret",
        "passphrase",
        "password",
        "passwd",
        "api_key",
        "apikey",
        "api-key",
        "cookie",
        "authorization",
        "private_key",
        "credential",
    ]
    .iter()
    .any(|key| compact.contains(&format!("{key}:")) || compact.contains(&format!("{key}=")))
}

fn text_file(path: &Path) -> io::Result<Option<String>> {
    const LIMIT: u64 = 1024 * 1024;
    orbist_trace::skip!("File contents and paths remain local to import");
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    Ok(String::from_utf8(data)
        .ok()
        .filter(|text| text.len() as u64 <= LIMIT))
}

impl Selection {
    fn visit(&mut self, root: &Path, path: &str, skill: Option<&str>) -> io::Result<()> {
        orbist_trace::skip!("The migration reports aggregate counts without tracing filenames");
        let source = root.join(path);
        let metadata = match source.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            result => result?,
        };
        if path.len() > 512
            || path.matches('/').count() > 30
            || self.files.len() + self.omitted >= 10_000
        {
            return Err(io::Error::other("import limit exceeded"));
        }
        if metadata.is_dir() {
            for entry in fs::read_dir(source)? {
                let name = entry?.file_name();
                let Some(name) = name.to_str() else {
                    self.omitted += 1;
                    continue;
                };
                let lower = name.to_ascii_lowercase();
                if name.starts_with('.')
                    || name.ends_with(['.', ' '])
                    || name.contains([':', '\\'])
                    || name.chars().any(char::is_control)
                    || matches!(
                        lower.as_str(),
                        "cache"
                            | "sessions"
                            | "history"
                            | "logs"
                            | "node_modules"
                            | "target"
                            | "dist"
                            | "__pycache__"
                            | "state"
                            | "tmp"
                    )
                    || [
                        "auth.",
                        "credentials",
                        "token.",
                        "secret",
                        "private_key",
                        "id_rsa",
                        "id_ed25519",
                        "history.",
                        ".pem",
                        ".key",
                        ".log",
                        ".sqlite",
                        ".jsonl",
                    ]
                    .iter()
                    .any(|part| lower.contains(part))
                {
                    self.omitted += 1;
                    continue;
                }
                self.visit(root, &format!("{path}/{name}"), skill)?;
            }
        } else if metadata.is_file()
            && self
                .tracked
                .as_ref()
                .is_none_or(|tracked| tracked.contains(path))
            && let Some(text) = text_file(&source)?
            && !suspect(&text)
            && !suspect(path)
        {
            self.bytes += text.len();
            if self.bytes > 12 * 1024 * 1024 {
                return Err(io::Error::other("import exceeds 12 MiB"));
            }
            if let Some(prefix) = skill
                && let Some(relative) = path.strip_prefix(prefix)
                && path.ends_with("/SKILL.md")
            {
                let target = format!("skills{relative}");
                if self.assets.insert(target, path.into()).is_some() {
                    return Err(io::Error::other(
                        "duplicate native skill; resolve the conflict before importing",
                    ));
                }
            }
            self.files.insert(path.into(), text);
        } else {
            self.omitted += 1;
        }
        Ok(())
    }

    fn local(&mut self, root: &Path) -> io::Result<()> {
        orbist_trace::skip!("Native profiles are read without exposing their settings");
        for &(profile, settings, skills) in NATIVE {
            if super::ensure_inside_workspace(root, Path::new(skills)).is_ok() {
                self.visit(root, skills, Some(skills))?;
            }
            let Ok(path) = super::ensure_inside_workspace(root, Path::new(settings)) else {
                continue;
            };
            if !path.is_file() {
                continue;
            }
            let Some(text) = text_file(&path)? else {
                self.omitted += 1;
                continue;
            };
            let parsed = if profile == "codex" {
                toml::from_str::<Value>(&text).ok()
            } else {
                serde_json::from_str::<Value>(&text).ok()
            };
            let Some(Value::Object(mut values)) = parsed else {
                self.omitted += 1;
                continue;
            };
            let before = values.len();
            values.retain(|key, value| {
                matches!(
                    key.as_str(),
                    "model" | "model_reasoning_effort" | "defaultModel" | "theme" | "language"
                ) && value.as_str().is_some_and(|s| {
                    !s.is_empty()
                        && s.len() <= 128
                        && s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"._-/".contains(&c))
                        && !suspect(s)
                })
            });
            self.omitted += before - values.len();
            if !values.is_empty() {
                self.profiles
                    .insert(profile.into(), json!({"settings": values}));
            }
        }
        Ok(())
    }

    fn write(&self, parent: &Path, destination: &Path) -> io::Result<()> {
        orbist_trace::skip!("Only a fully staged home is published by migrate");
        let staging = tempfile::tempdir_in(parent)?;
        for (path, text) in &self.files {
            let target = staging.path().join(path);
            if let Some(dir) = target.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::File::create_new(target)
                .and_then(|mut file| io::Write::write_all(&mut file, text.as_bytes()))?;
        }
        let config =
            json!({"version": 1, "defaults": {"assets": self.assets}, "profile": self.profiles});
        fs::create_dir(staging.path().join(".orbist"))?;
        fs::write(
            staging.path().join(".orbist/config.toml"),
            toml::to_string(&config).map_err(io::Error::other)?,
        )?;
        super::home::load(staging.path(), &super::home::Target::default())
            .map_err(io::Error::other)?;
        fs::rename(staging.path(), destination)
    }
}

pub fn migrate(
    source: &Path,
    destination: &Path,
    local: bool,
    apply: bool,
    acknowledge: bool,
) -> Result<Value, String> {
    orbist_trace::event!("home.import", "local":local, "apply":apply);
    if local && apply && !acknowledge {
        return Err(WARNING.into());
    }
    if !source.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err("expected an existing source directory, not a link".into());
    }
    let source = source.canonicalize().map_err(|e| e.to_string())?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()
        .map_err(|_| "destination parent must exist")?;
    if destination.file_name().is_none()
        || !matches!(destination.symlink_metadata(),Err(e) if e.kind()==io::ErrorKind::NotFound)
        || (parent.starts_with(&source) && !(local && parent == source))
    {
        return Err("choose a new destination outside imported directories".into());
    }
    let mut selection = Selection::default();
    if local {
        selection.local(&source).map_err(|e| e.to_string())?;
    } else {
        if !source
            .join(".git")
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() || m.is_file())
        {
            return Err("expected a Git agent-home checkout".into());
        }
        let mut git = Command::new("git");
        crate::execution::NativeLaunch::apply_base_env(&mut git, false);
        if let Some(path) = crate::execution::Programs::installed().launch_path() {
            git.env("PATH", path);
        }
        let output = git
            .arg("-C")
            .arg(&source)
            .args([
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "ls-files",
                "--cached",
                "-z",
                "--",
            ])
            .args(GIT_ROOTS)
            .output()
            .map_err(|_| "Git is required to inspect the agent-home index")?;
        if !output.status.success() {
            return Err("cannot read the agent-home Git index".into());
        }
        selection.tracked = Some(
            output
                .stdout
                .split(|b| *b == 0)
                .filter_map(|name| std::str::from_utf8(name).ok().map(str::to_owned))
                .collect(),
        );
        for &root in GIT_ROOTS {
            selection
                .visit(&source, root, (root == "skills").then_some(root))
                .map_err(|e| e.to_string())?;
        }
    }
    if apply {
        selection
            .write(&parent, destination)
            .map_err(|e| e.to_string())?;
    }
    Ok(json!({
        "applied": apply,
        "warning": local.then_some(WARNING),
        "files": selection.files.keys().collect::<Vec<_>>(),
        "profiles": selection.profiles.keys().collect::<Vec<_>>(),
        "omitted": selection.omitted,
        "assets": selection.assets,
    }))
}
