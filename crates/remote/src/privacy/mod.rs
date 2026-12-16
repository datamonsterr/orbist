use serde_json::{Map, Value};
use std::path::Path;

pub const REDACTED_CREDENTIAL: &str = "[redacted]";
pub const REDACTED_HOME: &str = "<instance home>";

#[derive(Default)]
pub struct ToolRedaction {
    needles: Vec<(String, &'static str)>,
}

impl ToolRedaction {
    #[must_use]
    pub fn new(bearer_token: &str, home: Option<&Path>) -> Self {
        orbist_trace::skip!(
            "ToolRedaction::new handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        let mut home_paths = Vec::new();
        if let Some(home) = home {
            let canonical = std::fs::canonicalize(home).ok();
            for path in [Some(home.to_path_buf()), canonical].into_iter().flatten() {
                let path = path.to_string_lossy().trim_end_matches('/').to_owned();
                if !path.is_empty() {
                    home_paths.push(path);
                }
            }
        }
        Self::from_paths(bearer_token, &home_paths)
    }

    #[must_use]
    pub fn from_paths(bearer_token: &str, home_paths: &[String]) -> Self {
        orbist_trace::skip!(
            "ToolRedaction::from_paths handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        let mut needles: Vec<(String, &'static str)> = Vec::new();
        if !bearer_token.is_empty() {
            needles.push((bearer_token.to_owned(), REDACTED_CREDENTIAL));
        }
        for path in home_paths.iter().filter(|p| !p.is_empty()) {
            needles.push((path.clone(), REDACTED_HOME));
        }
        Self::sort_and_dedup(&mut needles);
        Self { needles }
    }

    #[must_use]
    pub fn with_extra_secrets<'a>(mut self, secrets: impl IntoIterator<Item = &'a str>) -> Self {
        orbist_trace::skip!(
            "ToolRedaction::with_extra_secrets handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        for secret in secrets {
            if !secret.is_empty() {
                self.needles.push((secret.to_owned(), REDACTED_CREDENTIAL));
            }
        }
        Self::sort_and_dedup(&mut self.needles);
        self
    }

    fn sort_and_dedup(needles: &mut Vec<(String, &'static str)>) {
        orbist_trace::skip!(
            "ToolRedaction::sort_and_dedup handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        needles.sort_by(|(a, _), (b, _)| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        needles.dedup_by(|a, b| a.0 == b.0);
    }

    #[must_use]
    pub fn replace_all(&self, text: &str) -> String {
        orbist_trace::skip!(
            "ToolRedaction::replace_all handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        if self.needles.is_empty() || text.is_empty() {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        'scan: while let Some(c) = rest.chars().next() {
            for (needle, replacement) in &self.needles {
                if !needle.is_empty() && rest.starts_with(needle.as_str()) {
                    out.push_str(replacement);
                    rest = &rest[needle.len()..];
                    continue 'scan;
                }
            }
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        out
    }

    #[must_use]
    pub fn scrub_text(&self, text: &str) -> String {
        orbist_trace::skip!(
            "ToolRedaction::scrub_text handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        let exact = self.replace_all(text);
        let mut out = String::with_capacity(exact.len());
        for line in exact.split_inclusive(['\r', '\n']) {
            if let Some((name, rest)) = line.split_once(':')
                && matches!(
                    name.trim().to_ascii_lowercase().as_str(),
                    "authorization" | "proxy-authorization" | "cookie" | "set-cookie"
                )
            {
                out.push_str(name);
                out.push_str(": [redacted]");
                out.push_str(&rest[rest.trim_end_matches(['\r', '\n']).len()..]);
            } else {
                out.push_str(line);
            }
        }
        out
    }

    pub fn scrub_value(&self, value: &mut Value) -> bool {
        orbist_trace::skip!(
            "ToolRedaction::scrub_value handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        self.scrub(value, false)
    }

    pub fn scrub_target(&self, input: &mut Value) {
        orbist_trace::skip!(
            "ToolRedaction::scrub_target handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        self.scrub(input, true);
    }

    fn scrub(&self, value: &mut Value, target: bool) -> bool {
        orbist_trace::skip!(
            "ToolRedaction::scrub handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        let mut budget = 64 * 1024;
        match self.walk(value, 32, &mut budget, target) {
            Some(changed) if !target || value.is_object() || !changed => changed,
            _ => {
                *value = Value::Null;
                true
            }
        }
    }

    fn walk(
        &self,
        value: &mut Value,
        depth: usize,
        budget: &mut usize,
        target: bool,
    ) -> Option<bool> {
        orbist_trace::skip!(
            "ToolRedaction::walk handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        let depth = depth.checked_sub(1)?;
        *budget = budget.checked_sub(1)?;
        let mut changed = false;
        match value {
            Value::String(s) => {
                *budget = budget.checked_sub(s.len())?;
                let clean = self.scrub_text(s);
                if clean != *s {
                    *s = clean;
                    changed = true;
                }
            }
            Value::Array(items) => {
                for item in items {
                    changed |= self.walk(item, depth, budget, false)?;
                }
            }
            Value::Object(map) => {
                if map.len() > 256 {
                    return None;
                }
                for (key, mut v) in std::mem::take(map) {
                    *budget = budget.checked_sub(key.len())?;
                    let clean = self.scrub_text(&key);
                    let modified = if is_secret_name(&key) && !v.is_null() {
                        let modified = v != REDACTED_CREDENTIAL;
                        v = Value::from(REDACTED_CREDENTIAL);
                        modified
                    } else {
                        self.walk(&mut v, depth, budget, false)?
                    };
                    if modified || clean != key {
                        changed = true;
                        if target {
                            if key == "path" {
                                return None;
                            }
                            continue;
                        }
                    }
                    insert_apart(map, &clean, v);
                }
            }
            _ => {}
        }
        Some(changed)
    }
}

fn is_secret_name(key: &str) -> bool {
    orbist_trace::skip!(
        "is_secret_name is a read-only or arithmetic helper for the tool redaction; its caller records any transition"
    );
    let name = key.to_ascii_lowercase().replace(['-', '_'], "");
    name == "auth"
        || [
            "token",
            "secret",
            "passw",
            "session",
            "cookie",
            "credential",
            "authoriz",
            "apikey",
            "csrf",
            "xsrf",
            "otp",
            "cvc",
            "cvv",
            "privatekey",
            "bearer",
        ]
        .iter()
        .any(|part| name.contains(part))
}

fn insert_apart(map: &mut Map<String, Value>, key: &str, value: Value) {
    orbist_trace::skip!(
        "insert_apart is a deterministic or low-level step of the tool redaction and its owning caller records the resulting state change"
    );
    let mut n = 2;
    let mut candidate = key.to_owned();
    while map.contains_key(&candidate) {
        candidate = format!("{key} {n}");
        n += 1;
    }
    map.insert(candidate, value);
}

#[cfg(test)]
mod tests;
