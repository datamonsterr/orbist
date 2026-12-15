use std::{fs, io, path::Path};

use super::Harness;

#[must_use]
pub fn shared_state(harness: Harness) -> &'static [(&'static str, &'static str)] {
    match harness {
        Harness::Codex => &[
            ("sessions/", "sessions"),
            ("archived_sessions/", "archived_sessions"),
            ("AGENTS.md", "AGENTS.md"),
            ("non-secret caches", "cache"),
        ],
        Harness::Claude => &[("transcripts", "projects")],
        _ => &[],
    }
}

#[cfg(unix)]
fn link(original: &Path, alias: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(original, alias)
}

#[cfg(windows)]
fn link(original: &Path, alias: &Path) -> io::Result<()> {
    if original.is_dir() {
        std::os::windows::fs::symlink_dir(original, alias)
    } else {
        std::os::windows::fs::symlink_file(original, alias)
    }
}

pub fn share_state(harness: Harness, from: &Path, to: &Path) -> io::Result<Vec<&'static str>> {
    fs::create_dir_all(to)?;
    let mut shared = Vec::new();
    for &(label, relative) in shared_state(harness) {
        let original = from.join(relative);
        let alias = to.join(relative);
        if !original.exists() {
            continue;
        }
        if fs::symlink_metadata(&alias).is_err() {
            link(&original, &alias)?;
        }
        if fs::canonicalize(&alias)? == fs::canonicalize(&original)? {
            shared.push(label);
        }
    }
    Ok(shared)
}
