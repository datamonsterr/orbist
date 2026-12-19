#![allow(clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

fn sources(path: &Path, found: &mut Vec<PathBuf>) {
    if path.is_dir() {
        for entry in fs::read_dir(path).expect("readable source folder") {
            sources(&entry.expect("readable entry").path(), found);
        }
    } else if path.extension().is_some_and(|ext| ext == "rs") {
        found.push(path.to_owned());
    }
}

fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

const NOT_ICONS: [&str; 3] = ["download-model", "review", "deploy"];

fn calls(before: &str, calls: &[&str]) -> bool {
    calls.iter().any(|call| {
        before.strip_suffix(call).is_some_and(|prefix| {
            !prefix.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        })
    })
}

fn named_icons(source: &str, in_boards: bool) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = source;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('"') else { break };
        let text = &after[..end];
        let before = rest[..start].trim_end();
        let following = after[end + 1..].trim_start();
        let called = calls(before, &["icon(", "glyph("])
            || (in_boards && calls(before, &["lined(", "flag(", "level(", "line(", "setting("]));
        let listed = in_boards
            && before.ends_with('(')
            && following
                .strip_prefix(',')
                .is_some_and(|next| next.trim_start().starts_with("tr!("));
        if is_name(text) && (called || listed) && !NOT_ICONS.contains(&text) {
            found.push(text.to_owned());
        }
        rest = &after[end + 1..];
    }
    found
}

#[test]
fn every_icon_named_in_the_source_is_embedded() {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    let mut missing = Vec::new();
    let mut checked = 0;
    for file in files {
        let text = fs::read_to_string(&file).expect("readable source");
        let in_boards = file.components().any(|part| part.as_os_str() == "boards");
        for name in named_icons(&text, in_boards) {
            checked += 1;
            if !orbist_desktop::assets::has(&format!("icons/{name}.svg")) {
                missing.push(format!("{}: {name}", file.display()));
            }
        }
    }
    assert!(checked > 100, "only {checked} icon names found");
    assert!(missing.is_empty(), "{missing:#?}");
}
