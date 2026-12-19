use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs, io,
    path::{Component, Path, PathBuf},
};

use orbist_domain::projects::ProjectId;
use orbist_fleet::{Coordinator, ReplicaError};
use serde::{Deserialize, Serialize};

use crate::journal;

const MAX_WALK_DEPTH: usize = 6;
const MAX_WALK_FILES: usize = 512;
const MAX_FILE_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct Sources<'a> {
    pub spec: &'a str,
    pub documentation: &'a str,
    pub code: &'a str,
    pub tests: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub location: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drift {
    pub setting: String,
    pub readings: Vec<Reading>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriftScan {
    pub drifts: Vec<Drift>,
    pub agreed: Vec<String>,
    pub compared: usize,
}

fn value_after(rest: &str) -> String {
    orbist_trace::skip!("Pure value extraction helper for drift readings");
    rest.trim_start_matches(|next: char| !next.is_alphanumeric())
        .chars()
        .take_while(|next| next.is_alphanumeric() || *next == '.')
        .collect()
}

fn is_ident_char(ch: char) -> bool {
    orbist_trace::skip!("Pure character classification helper for drift matching");
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
}

fn reading_in_content(
    content: &str,
    file: &str,
    setting: &str,
    require_separator: bool,
) -> Option<Reading> {
    orbist_trace::skip!("Pure line scanner over file content already loaded for drift check");
    content.lines().zip(1..).find_map(|(line, number)| {
        for (start, _) in line.match_indices(setting) {
            let before = line[..start].chars().next_back();
            let rest = &line[start + setting.len()..];
            let after = rest.chars().next();
            if before.is_some_and(is_ident_char) || after.is_some_and(is_ident_char) {
                continue;
            }
            if require_separator
                && !rest
                    .trim_start_matches('`')
                    .trim_start()
                    .starts_with(['=', ':', ','])
            {
                continue;
            }
            let value = value_after(rest);
            if !value.is_empty() {
                return Some(Reading {
                    location: format!("{file}:{number}"),
                    value,
                });
            }
        }
        None
    })
}

fn candidate_setting(line: &str) -> Option<String> {
    orbist_trace::skip!("Pure parser for candidate setting keys in specification files");
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let trimmed = trimmed.strip_prefix("- ").unwrap_or(trimmed).trim_start();
    let split = trimmed.find(['=', ':'])?;
    let (raw_key, rest_with_sep) = trimmed.split_at(split);
    let sep = rest_with_sep.chars().next()?;
    let rest = &rest_with_sep[sep.len_utf8()..];
    if sep == ':' && rest.starts_with("//") {
        return None;
    }
    let key = raw_key.trim();
    let key = key
        .strip_prefix('`')
        .and_then(|inner| inner.strip_suffix('`'))
        .unwrap_or(key);
    let mut chars = key.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() || !chars.all(is_ident_char) {
        return None;
    }
    if matches!(key.to_ascii_lowercase().as_str(), "http" | "https") {
        return None;
    }
    (!value_after(rest).is_empty()).then(|| key.to_owned())
}

fn discover_settings(content: &str) -> Vec<String> {
    orbist_trace::skip!("Pure setting discovery over specification file content");
    let mut seen = BTreeSet::new();
    let mut settings = Vec::new();
    for key in content.lines().filter_map(candidate_setting) {
        if seen.insert(key.clone()) {
            settings.push(key);
        }
    }
    settings
}

fn relative_display(root: &Path, canonical: &Path) -> Option<String> {
    orbist_trace::skip!("Pure relative path formatter for drift reading locations");
    let rel = canonical.strip_prefix(root).ok()?;
    let parts: Vec<&str> = rel
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn resolve_repo_file(root: &Path, relative: &str) -> Option<(String, PathBuf)> {
    orbist_trace::skip!("Confines drift source lookup to files inside the repository root");
    if relative.is_empty() {
        return None;
    }
    let path = Path::new(relative);
    if !path
        .components()
        .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let canonical = fs::canonicalize(root.join(path)).ok()?;
    if !canonical.starts_with(root) || !canonical.is_file() {
        return None;
    }
    relative_display(root, &canonical).map(|display| (display, canonical))
}

fn is_skipped_dir(name: &OsStr) -> bool {
    orbist_trace::skip!("Pure directory filter for bounded drift scan");
    let Some(name) = name.to_str() else {
        return true;
    };
    name.starts_with('.') || matches!(name, "target" | "node_modules" | "vendor")
}

fn is_comparison_file(path: &Path) -> bool {
    orbist_trace::skip!("Pure extension filter for bounded drift scan");
    matches!(
        path.extension().and_then(OsStr::to_str),
        Some("md" | "rs" | "ts" | "tsx" | "js" | "py" | "go" | "toml" | "json" | "yaml" | "yml")
    )
}

fn walk_comparison_files(
    root: &Path,
    dir: &Path,
    depth: usize,
    seen: &mut BTreeSet<PathBuf>,
    out: &mut Vec<(String, PathBuf)>,
) {
    orbist_trace::skip!("Bounded read-only repository walk for drift comparison files");
    if depth > MAX_WALK_DEPTH || out.len() >= MAX_WALK_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    for path in paths {
        if out.len() >= MAX_WALK_FILES {
            return;
        }
        let Ok(file_type) = fs::symlink_metadata(&path).map(|meta| meta.file_type()) else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if depth < MAX_WALK_DEPTH && path.file_name().is_some_and(|name| !is_skipped_dir(name))
            {
                walk_comparison_files(root, &path, depth + 1, seen, out);
            }
            continue;
        }
        if !file_type.is_file() || !is_comparison_file(&path) {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.len() > MAX_FILE_BYTES {
            continue;
        }
        let Ok(canonical) = fs::canonicalize(&path) else {
            continue;
        };
        if !canonical.starts_with(root) || !seen.insert(canonical.clone()) {
            continue;
        }
        if let Some(display) = relative_display(root, &canonical) {
            out.push((display, canonical));
        }
    }
}

fn reading(repository: &Path, file: &str, setting: &str) -> io::Result<Option<Reading>> {
    orbist_trace::skip!("Read-only single-file drift lookup for spec_drift");
    let content = match fs::read_to_string(repository.join(file)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    Ok(content.lines().zip(1..).find_map(|(line, number)| {
        let (_, rest) = line.split_once(setting)?;
        Some(Reading {
            location: format!("{file}:{number}"),
            value: value_after(rest),
        })
    }))
}

pub fn scan_drift(
    repository: &Path,
    sources: &Sources<'_>,
    settings: &[&str],
) -> Result<DriftScan, String> {
    orbist_trace::skip!("Read-only drift scan; callers record outcomes via apply_drift_scan");
    let missing_spec = || {
        format!(
            "Could not check for drift: specification file not found at {}",
            sources.spec
        )
    };
    let root = fs::canonicalize(repository).map_err(|_| missing_spec())?;
    let (spec_display, spec_path) =
        resolve_repo_file(&root, sources.spec).ok_or_else(missing_spec)?;
    let spec_content = fs::read_to_string(&spec_path).map_err(|_| missing_spec())?;

    let explicit_settings = !settings.is_empty();
    let keys: Vec<String> = if explicit_settings {
        settings
            .iter()
            .map(|setting| (*setting).to_owned())
            .collect()
    } else {
        let discovered = discover_settings(&spec_content);
        if discovered.is_empty() {
            return Err(format!(
                "Could not check for drift: no settings found in {} to compare",
                sources.spec
            ));
        }
        discovered
    };

    let mut seen = BTreeSet::new();
    seen.insert(spec_path);
    let mut comparison_files = Vec::new();
    for explicit in [sources.documentation, sources.code, sources.tests] {
        if let Some((display, canonical)) = resolve_repo_file(&root, explicit)
            && seen.insert(canonical.clone())
        {
            comparison_files.push((display, canonical));
        }
    }
    if sources.code.is_empty() || sources.tests.is_empty() || settings.is_empty() {
        walk_comparison_files(&root, &root, 0, &mut seen, &mut comparison_files);
    }

    let require_separator = !explicit_settings;
    let mut readings_by_setting: Vec<Vec<Reading>> = vec![Vec::new(); keys.len()];
    for (index, key) in keys.iter().enumerate() {
        if let Some(found) =
            reading_in_content(&spec_content, &spec_display, key, require_separator)
        {
            readings_by_setting[index].push(found);
        }
    }

    let mut readable_comparisons = 0usize;
    for (display, path) in &comparison_files {
        let Ok(content) = fs::read_to_string(path) else {
            continue;
        };
        readable_comparisons += 1;
        for (index, key) in keys.iter().enumerate() {
            if let Some(found) = reading_in_content(&content, display, key, require_separator) {
                readings_by_setting[index].push(found);
            }
        }
    }
    if readable_comparisons == 0 {
        return Err(
            "Could not check for drift: no documentation, code or test files found to compare"
                .to_owned(),
        );
    }

    let mut drifts = Vec::new();
    let mut agreed = Vec::new();
    let mut compared = 0usize;
    for (setting, readings) in keys.into_iter().zip(readings_by_setting) {
        if readings.len() > 1 {
            compared += 1;
            if readings
                .iter()
                .all(|found| found.value == readings[0].value)
            {
                agreed.push(setting);
            } else {
                drifts.push(Drift { setting, readings });
            }
        } else if explicit_settings && readings.len() == 1 {
            compared += 1;
            drifts.push(Drift { setting, readings });
        }
    }
    if drifts.is_empty() && agreed.is_empty() {
        return Err(format!(
            "Could not check for drift: no comparison files matched settings from {}",
            sources.spec
        ));
    }
    Ok(DriftScan {
        drifts,
        agreed,
        compared,
    })
}

pub fn apply_drift_scan(
    home: &mut Coordinator,
    project: ProjectId,
    scan: &DriftScan,
) -> Result<(), ReplicaError> {
    let prefix = drift_prefix(project);
    let mut changes = Vec::with_capacity(scan.agreed.len() + scan.drifts.len());
    for setting in &scan.agreed {
        changes.push(journal::delete(format!("{prefix}{setting}")));
    }
    for item in &scan.drifts {
        changes.push(journal::put(format!("{prefix}{}", item.setting), item)?);
    }
    if !changes.is_empty() {
        home.commit_with(None, &changes)
            .map_err(|_| ReplicaError::Unreplicated)?;
    }
    orbist_trace::event!(
        "spec.drift_checked",
        "project": project.0,
        "count": scan.drifts.len(),
        "compared": scan.compared
    );
    Ok(())
}

pub fn spec_drift(
    repository: &Path,
    sources: &Sources<'_>,
    settings: &[&str],
) -> io::Result<Vec<Drift>> {
    orbist_trace::skip!("Read-only drift scan; callers record the resulting drift cards");
    let files = [
        sources.spec,
        sources.documentation,
        sources.code,
        sources.tests,
    ];
    let mut drift = Vec::new();
    for setting in settings {
        let mut readings = Vec::new();
        for file in files.into_iter().filter(|file| !file.is_empty()) {
            readings.extend(reading(repository, file, setting)?);
        }
        let agreed = readings.len() > 1
            && readings
                .iter()
                .all(|found| found.value == readings[0].value);
        if !agreed {
            drift.push(Drift {
                setting: (*setting).to_owned(),
                readings,
            });
        }
    }
    Ok(drift)
}

fn drift_prefix(project: ProjectId) -> String {
    orbist_trace::skip!("Pure key helper for stored drift cards");
    format!("drift/{}/", project.0)
}

pub fn store_drift(
    home: &mut Coordinator,
    project: ProjectId,
    drifts: &[Drift],
) -> Result<(), ReplicaError> {
    let prefix = drift_prefix(project);
    let mut changes: Vec<_> = journal::keys(home, &prefix)?
        .into_iter()
        .map(journal::delete)
        .collect();
    for item in drifts {
        changes.push(journal::put(format!("{prefix}{}", item.setting), item)?);
    }
    if !changes.is_empty() {
        home.commit_with(None, &changes)
            .map_err(|_| ReplicaError::Unreplicated)?;
    }
    orbist_trace::event!("spec.drift_checked", "project": project.0, "count": drifts.len());
    Ok(())
}

pub fn drifts(home: &Coordinator, project: ProjectId) -> Result<Vec<Drift>, ReplicaError> {
    orbist_trace::skip!("Read-only listing of stored spec drift findings");
    journal::list(home, &drift_prefix(project))
}

pub fn clear_drift(
    home: &mut Coordinator,
    project: ProjectId,
    setting: &str,
) -> Result<(), ReplicaError> {
    let key = format!("{}{setting}", drift_prefix(project));
    home.commit_with(None, &[journal::delete(key)])
        .map_err(|_| ReplicaError::Unreplicated)?;
    orbist_trace::event!("spec.drift_cleared", "project": project.0, "setting": setting);
    Ok(())
}
