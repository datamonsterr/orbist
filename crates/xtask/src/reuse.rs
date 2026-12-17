use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

const EVIDENCE: &str = "parity";
const MANIFEST: &str = "reuse.toml";
const DOCUMENTATION: &str = "README.md";
const TOKEN_PREFIXES: [&str; 6] = ["sk-", "ghp_", "gho_", "github_pat_", "xoxb-", "AKIA"];
const MARKERS: [&str; 2] = ["canary", "PRIVATE KEY-----"];

#[derive(Deserialize)]
struct Inventory {
    #[serde(default)]
    fixture: Vec<Fixture>,
    #[serde(default)]
    dependency: Vec<Dependency>,
    #[serde(default)]
    reference: Vec<Reference>,
}

#[derive(Deserialize)]
struct Fixture {
    path: String,
    #[serde(default)]
    origin: String,
    #[serde(default)]
    revision: String,
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    license: String,
    #[serde(default)]
    capture: String,
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    #[serde(default)]
    origin: String,
    #[serde(default)]
    revision: String,
    #[serde(default)]
    license: String,
    #[serde(default)]
    notice: String,
}

#[derive(Deserialize)]
struct Reference {
    name: String,
    #[serde(default)]
    origin: String,
    #[serde(default)]
    revision: String,
    #[serde(default)]
    license: String,
    #[serde(default)]
    status: String,
}

#[derive(Deserialize)]
struct Deny {
    licenses: Licenses,
}

#[derive(Deserialize)]
struct Licenses {
    allow: Vec<String>,
}

pub(super) fn check(workspace: &Path, checkout: &Path) -> Result<bool, String> {
    let evidence = checkout.join(EVIDENCE);
    let inventory: Inventory = toml::from_str(&super::read_text(&evidence.join(MANIFEST))?)
        .map_err(|error| format!("{MANIFEST}: {error}"))?;
    let deny: Deny = toml::from_str(&super::read_text(&workspace.join("deny.toml"))?)
        .map_err(|error| format!("deny.toml: {error}"))?;
    let mut findings = Vec::new();
    for fixture in &inventory.fixture {
        let content = fs::read(evidence.join(&fixture.path)).unwrap_or_default();
        findings.extend(
            judge_fixture(fixture, &content, &deny.licenses)
                .into_iter()
                .map(|reason| format!("{}: {reason}", fixture.path)),
        );
    }
    for dependency in &inventory.dependency {
        findings.extend(
            judge_dependency(dependency, checkout, &deny.licenses)
                .into_iter()
                .map(|reason| format!("{}: {reason}", dependency.name)),
        );
    }
    for reference in &inventory.reference {
        findings.extend(
            judge_reference(reference, &deny.licenses)
                .into_iter()
                .map(|reason| format!("{}: {reason}", reference.name)),
        );
    }
    let readme_path = checkout.join(DOCUMENTATION);
    if readme_path.is_file() {
        let readme = super::read_text(&readme_path)?;
        for (name, url) in readme_sources(&readme) {
            let repo = normalize_repo(&url);
            let tracked = inventory
                .dependency
                .iter()
                .any(|dependency| normalize_repo(&dependency.origin) == repo)
                || inventory
                    .reference
                    .iter()
                    .any(|reference| normalize_repo(&reference.origin) == repo);
            if !tracked {
                findings.push(format!(
                    "{name}: missing provenance or reference-only status"
                ));
            }
        }
    }
    for path in evidence_files(&evidence)? {
        if !inventory
            .fixture
            .iter()
            .any(|fixture| Path::new(&fixture.path) == path)
        {
            findings.push(format!("{}: no provenance", path.display()));
        }
    }
    for finding in &findings {
        println!("{finding}");
    }
    Ok(findings.is_empty())
}

fn judge_source(
    origin: &str,
    revision: &str,
    license: &str,
    licenses: &Licenses,
) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    if origin.is_empty() {
        reasons.push("missing origin");
    }
    if revision.is_empty() {
        reasons.push("missing revision");
    }
    if !licenses.allow.iter().any(|allowed| allowed == license) {
        reasons.push("license is not allowed");
    }
    reasons
}

fn judge_fixture(fixture: &Fixture, content: &[u8], licenses: &Licenses) -> Vec<&'static str> {
    let mut reasons = judge_source(
        &fixture.origin,
        &fixture.revision,
        &fixture.license,
        licenses,
    );
    let digest: String = Sha256::digest(content)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _infallible = write!(hex, "{byte:02x}").is_ok();
            hex
        });
    if digest != fixture.sha256 {
        reasons.push("digest differs from the recording");
    }
    if !matches!(
        fixture.capture.as_str(),
        "recorded" | "scrubbed" | "authored"
    ) {
        reasons.push("live capture or unknown capture kind");
    }
    let text = String::from_utf8_lossy(content);
    if ["real_data", "realData", "session_content", "sessionContent"]
        .iter()
        .any(|key| {
            text.split(&format!("\"{key}\""))
                .skip(1)
                .any(|rest| rest.trim_start().starts_with(':'))
        })
    {
        reasons.push("real data or session content marker");
    }
    if carries_credential(&text) {
        reasons.push("credential or canary pattern");
    }
    reasons
}

fn judge_dependency(
    dependency: &Dependency,
    checkout: &Path,
    licenses: &Licenses,
) -> Vec<&'static str> {
    let mut reasons = judge_source(
        &dependency.origin,
        &dependency.revision,
        &dependency.license,
        licenses,
    );
    if dependency.notice.is_empty() || !checkout.join(&dependency.notice).is_file() {
        reasons.push("missing notice");
    }
    reasons
}

fn judge_reference(reference: &Reference, licenses: &Licenses) -> Vec<&'static str> {
    let mut reasons = judge_source(
        &reference.origin,
        &reference.revision,
        &reference.license,
        licenses,
    );
    if reference.status != "reference-only" {
        reasons.push("expected reference-only status");
    }
    reasons
}

fn readme_sources(readme: &str) -> Vec<(String, String)> {
    let mut in_section = false;
    let mut sources = Vec::new();
    for line in readme.lines() {
        let trimmed = line.trim();
        if trimmed == "## Reference Revisions" {
            in_section = true;
            continue;
        }
        if in_section && trimmed.starts_with("## ") {
            break;
        }
        if !in_section || !trimmed.starts_with('|') {
            continue;
        }
        let Some(cell) = trimmed.split('|').nth(1) else {
            continue;
        };
        let Some(open) = cell.find('[') else {
            continue;
        };
        let rest = &cell[open + 1..];
        let Some(split) = rest.find("](") else {
            continue;
        };
        let name = &rest[..split];
        let target = &rest[split + 2..];
        let Some(close) = target.find(')') else {
            continue;
        };
        let url = &target[..close];
        if url.starts_with("https://") {
            sources.push((name.to_owned(), url.to_owned()));
        }
    }
    sources
}

fn normalize_repo(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://github.com/") {
        let mut parts = rest.split('/');
        if let (Some(owner), Some(repo)) = (parts.next(), parts.next()) {
            let repo = repo.strip_suffix(".git").unwrap_or(repo);
            return format!(
                "https://github.com/{}/{}",
                owner.to_ascii_lowercase(),
                repo.to_ascii_lowercase()
            );
        }
    }
    trimmed
        .strip_suffix(".git")
        .unwrap_or(trimmed)
        .to_ascii_lowercase()
}

fn carries_credential(content: &str) -> bool {
    let token = |prefix: &str| {
        content.match_indices(prefix).any(|(start, _)| {
            let opens_word = !content[..start].ends_with(|before: char| before.is_alphanumeric());
            let long = content[start + prefix.len()..]
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .count()
                >= 8;
            opens_word && long
        })
    };
    MARKERS.iter().any(|marker| content.contains(marker))
        || TOKEN_PREFIXES.iter().any(|prefix| token(prefix))
}

fn evidence_files(evidence: &Path) -> Result<Vec<PathBuf>, String> {
    let mut pending = vec![evidence.to_path_buf()];
    let mut files = Vec::new();
    while let Some(directory) = pending.pop() {
        let entries = fs::read_dir(&directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?;
        for entry in entries {
            let path = entry
                .map_err(|error| format!("{}: {error}", directory.display()))?
                .path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let relative = path
                .strip_prefix(evidence)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if ![MANIFEST, DOCUMENTATION]
                .iter()
                .any(|own| relative == Path::new(own))
            {
                files.push(relative.to_path_buf());
            }
        }
    }
    files.sort();
    Ok(files)
}
