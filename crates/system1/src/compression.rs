use super::{Output, PrunePolicy, Tool, valid_ranges};
use std::{cmp::Reverse, collections::BTreeSet, ops::Range};

fn plain(bytes: &[u8]) -> Option<&str> {
    let s = std::str::from_utf8(bytes).ok()?;
    (!s.trim_start().starts_with(['{', '[', '<'])
        && !s
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\x1b')))
    .then_some(s)
}
fn normalized(s: &str) -> String {
    let mut chars = s.trim().chars().peekable();
    let mut clean = String::new();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.next_if_eq(&'[').is_some() {
            chars.find(|ch| ('@'..='~').contains(ch));
        } else {
            clean.extend(c.to_lowercase());
        }
    }
    clean
}
fn diagnostic(line: &str) -> bool {
    [
        "error",
        "warn",
        "fail",
        "panic",
        "fatal",
        "backtrace",
        "traceback",
        "exception",
        "stack",
        "caused by",
        "assert",
        " at ",
    ]
    .iter()
    .any(|s| line.contains(s))
        || line.as_bytes().windows(2).any(|pair| {
            pair[0] == b':' && pair[1].is_ascii_digit()
                || pair[0].is_ascii_digit() && pair[1] == b':'
        })
}
#[must_use]
pub fn compress(original: &Output, target_bytes: u32, spans: Option<&[Range<u32>]>) -> Output {
    let (Some(out), Some(err)) = (plain(&original.stdout), plain(&original.stderr)) else {
        return original.clone();
    };
    let target = target_bytes as usize;
    if out.len() + err.len() <= target {
        return original.clone();
    }
    let lines = [out, err].map(|s| s.split_inclusive('\n').collect::<Vec<_>>());
    let count = lines[0].len() + lines[1].len();
    let spans = spans.filter(|rs| valid_ranges(rs) && rs.iter().all(|r| r.end as usize <= count));
    let mut remaining = target;
    let mut index = 0usize;
    let mut optional = vec![];
    let mut keep = vec![false; count];
    for stream in &lines {
        let mut previous = String::new();
        let mut stack = false;
        for (i, line) in stream.iter().enumerate() {
            let clean = normalized(line);
            stack = clean.contains("backtrace")
                || clean.contains("traceback")
                || clean.contains("stack")
                || (stack && !clean.is_empty());
            let chosen = spans.is_some_and(|rs| {
                rs.get(rs.partition_point(|r| r.end as usize <= index))
                    .is_some_and(|r| r.start as usize <= index)
            });
            if i == 0 || i + 1 == stream.len() || stack || diagnostic(&clean) || chosen {
                keep[index] = true;
                remaining = remaining.saturating_sub(line.len());
            } else if spans.is_none() && clean != previous {
                optional.push((index, line.len()));
            }
            previous = clean;
            index += 1;
        }
    }
    for (i, size) in optional {
        if size <= remaining {
            keep[i] = true;
            remaining -= size;
        }
    }
    let mut mask = keep.into_iter();
    let [stdout, stderr] = lines.map(|v| {
        v.into_iter()
            .filter(|_| mask.next() == Some(true))
            .collect::<String>()
            .into_bytes()
    });
    Output {
        stdout,
        stderr,
        exit: original.exit,
    }
}
#[must_use]
pub fn prune(tools: &[Tool], policy: &PrunePolicy) -> Vec<usize> {
    let mut left = policy.max_bytes;
    let mut selected = vec![false; tools.len()];
    let mut ranked = vec![];
    for (i, t) in tools.iter().enumerate() {
        if policy.called.contains(&t.name) || policy.required.contains(&t.name) {
            selected[i] = true;
            left = left.saturating_sub(t.schema_bytes);
        } else {
            ranked.push((Reverse(t.relevance), &t.name, i));
        }
    }
    ranked.sort_unstable();
    for (_, _, i) in ranked {
        if let Some(next) = left.checked_sub(tools[i].schema_bytes) {
            selected[i] = true;
            left = next;
        }
    }
    (0..tools.len()).filter(|&i| selected[i]).collect()
}
fn terms(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 3)
        .map(str::to_owned)
        .collect()
}
#[must_use]
pub fn relevance(context: &str, name: &str, description: &str) -> u32 {
    let wanted = terms(context);
    let offered = terms(&format!("{name} {description}"));
    u32::try_from(wanted.intersection(&offered).count()).unwrap_or(u32::MAX)
}
