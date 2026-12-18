#![allow(clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn root(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

fn sources(path: &Path, found: &mut Vec<PathBuf>) {
    if path.is_dir() {
        for entry in fs::read_dir(path).expect("readable source folder") {
            sources(&entry.expect("readable entry").path(), found);
        }
    } else {
        found.push(path.to_owned());
    }
}

fn views() -> Vec<PathBuf> {
    let mut found = Vec::new();
    sources(&root("src/ui"), &mut found);
    found.push(root("src/pages.rs"));
    found.push(root("src/keys.rs"));
    found
}

struct Literal {
    text: String,
    translated: bool,
    trace_reason: bool,
    line: usize,
}

fn literals(source: &str) -> Vec<Literal> {
    let mut found = Vec::new();
    let mut chars = source.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if c == '\'' {
            let mut rest = source[start + 1..].chars();
            let skip = match (rest.next(), rest.next()) {
                (Some('\\'), _) => 3,
                (Some(_), Some('\'')) => 2,
                _ => 0,
            };
            for _ in 0..skip {
                chars.next();
            }
        }
        if c != '"' {
            continue;
        }
        let mut text = String::new();
        while let Some((_, c)) = chars.next() {
            match c {
                '"' => break,
                '\\' => match chars.next() {
                    Some((_, 'n')) => text.push('\n'),
                    Some((_, '\n')) => {
                        while chars.peek().is_some_and(|(_, c)| c.is_whitespace()) {
                            chars.next();
                        }
                    }
                    Some((_, 'u')) => {
                        let code: String = chars
                            .by_ref()
                            .map(|(_, c)| c)
                            .skip(1)
                            .take_while(|c| *c != '}')
                            .collect();
                        let code = u32::from_str_radix(&code, 16).expect("unicode escape");
                        text.extend(char::from_u32(code));
                    }
                    Some((_, c)) => text.push(c),
                    None => break,
                },
                c => text.push(c),
            }
        }
        let before = source[..start].trim_end();
        found.push(Literal {
            text,
            translated: before.ends_with("tr!("),
            trace_reason: before.ends_with("orbist_trace::skip!("),
            line: source[..start].matches('\n').count() + 1,
        });
    }
    found
}

fn prose(text: &str) -> bool {
    let mut outside = String::new();
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            c if depth == 0 => outside.push(c),
            _ => {}
        }
    }
    let spaced = outside.trim().contains(' ') && outside.chars().any(char::is_alphabetic);
    let capitalized = outside.split(|c: char| !c.is_alphabetic()).any(|word| {
        let mut letters = word.chars();
        letters.next().is_some_and(char::is_uppercase)
            && letters.next().is_some_and(char::is_lowercase)
    });
    let worded = text.contains('{')
        && text.contains(' ')
        && outside
            .split(|c: char| !c.is_alphabetic())
            .any(|word| word.len() > 1);
    spaced || capitalized || worded
}

fn locale(code: &str) -> BTreeMap<String, String> {
    fs::read_to_string(root(&format!("locales/{code}.yml")))
        .expect("locale file")
        .lines()
        .filter(|line| line.starts_with('"'))
        .flat_map(|line| {
            serde_json::from_str::<BTreeMap<String, String>>(&format!("{{{line}}}"))
                .expect("a quoted key and value per line")
        })
        .collect()
}

fn placeholders(text: &str) -> Vec<&str> {
    let mut names: Vec<_> = text
        .split('{')
        .skip(1)
        .filter_map(|part| part.split_once('}').map(|(name, _)| name))
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn views_show_no_text_that_bypasses_the_locale_files() {
    let english = locale("en");
    let allowed = fs::read_to_string(root("tests/i02_locales.allow")).expect("allow list");
    let allowed: BTreeSet<&str> = allowed
        .lines()
        .map(|line| {
            line.strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(line)
        })
        .collect();
    let mut missing = Vec::new();
    for path in views() {
        let source = fs::read_to_string(&path).expect("readable source");
        for literal in literals(&source) {
            let known = english.contains_key(&literal.text);
            let skipped = !literal.translated
                && (literal.trace_reason
                    || !prose(&literal.text)
                    || allowed.contains(literal.text.as_str()));
            if !known && !skipped {
                let name = path.strip_prefix(root("")).expect("inside the crate");
                missing.push(format!(
                    "{}:{} {:?}",
                    name.display(),
                    literal.line,
                    literal.text
                ));
            }
        }
    }
    assert_eq!(missing, Vec::<String>::new());
}

#[test]
fn every_translation_answers_an_english_key_with_the_same_placeholders() {
    let english = locale("en");
    for &(name, code) in orbist_desktop::locale::LOCALES {
        if code == "en" {
            continue;
        }
        let translations = locale(code);
        assert!(translations.len() > 20, "{name}");
        for (key, value) in &translations {
            assert!(english.contains_key(key), "{code}: no English for {key:?}");
            assert_eq!(placeholders(key), placeholders(value), "{code}: {key:?}");
        }
    }
    for (key, value) in &english {
        assert_eq!(key, value);
    }
}

#[test]
fn only_trace_skip_reasons_escape_the_view_text_check() {
    let found = literals(
        "orbist_trace::skip!(\n    \"Render only; callers record changes\"\n);\ndiv().child(\"Tailscale is down\");",
    );
    let flags: Vec<(bool, bool)> = found
        .iter()
        .map(|literal| (literal.trace_reason, prose(&literal.text)))
        .collect();
    assert_eq!(flags, [(true, true), (false, true)]);
}
