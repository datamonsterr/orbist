use std::error::Error;

use aho_corasick::{AhoCorasick, BuildError};
use orbist_remote::privacy::ToolRedaction;
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Map, Value};

const MASK: &str = "[masked]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scrubbed(Value);

impl Scrubbed {
    #[must_use]
    pub fn value(&self) -> &Value {
        &self.0
    }
}

pub struct Scrubber {
    matcher: AhoCorasick,
}

#[derive(Default)]
struct Known {
    values: Vec<SecretString>,
    scrubber: Option<Scrubber>,
}

static KNOWN: std::sync::LazyLock<std::sync::RwLock<Known>> =
    std::sync::LazyLock::new(std::sync::RwLock::default);

fn contains_secret(text: &str) -> bool {
    orbist_trace::skip!("Called by trace privacy before recording");
    KNOWN.read().map_or(true, |known| {
        known
            .scrubber
            .as_ref()
            .map_or(!known.values.is_empty(), |s| s.matcher.is_match(text))
    })
}

impl Scrubber {
    pub fn protect(value: &SecretString) {
        orbist_trace::skip!("Registers a credential for output masking");
        orbist_trace::register_secret_check(contains_secret);
        let Ok(mut known) = KNOWN.write() else { return };
        if value.expose_secret().is_empty()
            || known
                .values
                .iter()
                .any(|old| old.expose_secret() == value.expose_secret())
        {
            return;
        }
        known.values.push(value.clone());
        known.scrubber = Self::new(known.values.iter().cloned()).ok();
    }

    #[must_use]
    pub fn machine_text(text: &str) -> String {
        orbist_trace::skip!("Sanitizes untrusted machine output before publication");
        let Ok(known) = KNOWN.read() else {
            return MASK.into();
        };
        if let Some(scrubber) = &known.scrubber {
            return scrubber.mask(text);
        }
        if !known.values.is_empty() {
            return MASK.into();
        }
        scrub_url_userinfo(&ToolRedaction::default().scrub_text(text))
    }

    pub fn new(secrets: impl IntoIterator<Item = SecretString>) -> Result<Self, BuildError> {
        let secrets: Vec<SecretString> = secrets
            .into_iter()
            .filter(|secret| !secret.expose_secret().is_empty())
            .collect();
        let matcher = AhoCorasick::new(secrets.iter().map(ExposeSecret::expose_secret))?;
        Ok(Self { matcher })
    }

    #[must_use]
    pub fn text(&self, text: &str) -> Scrubbed {
        Scrubbed(Value::String(self.mask(text)))
    }

    #[must_use]
    pub fn value(&self, value: &Value) -> Scrubbed {
        Scrubbed(self.walk(value))
    }

    #[must_use]
    pub fn error(&self, error: &dyn Error) -> Scrubbed {
        let chain = std::iter::successors(Some(error), |&inner| inner.source())
            .map(|inner| Value::String(self.mask(&inner.to_string())))
            .collect();
        Scrubbed(Value::Array(chain))
    }

    fn walk(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.mask(text)),
            Value::Array(items) => self.scrub_arguments(items),
            Value::Object(fields) => {
                let mut clean = Map::new();
                for (key, item) in fields {
                    let value = if is_secret_name(key) && !item.is_null() {
                        Value::from(MASK)
                    } else {
                        self.walk(item)
                    };
                    insert_apart(&mut clean, &self.mask(key), value);
                }
                Value::Object(clean)
            }
            Value::Number(number) if self.matcher.is_match(&number.to_string()) => {
                Value::String(MASK.to_owned())
            }
            other => other.clone(),
        }
    }

    fn scrub_arguments(&self, items: &[Value]) -> Value {
        let mut hide_value = false;
        let mut flags = true;
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            if std::mem::take(&mut hide_value) {
                out.push(Value::from(MASK));
                continue;
            }
            if flags && let Some(arg) = item.as_str() {
                if arg == "--" {
                    flags = false;
                } else if let Some((flag, _)) = arg.split_once('=')
                    && is_secret_flag_name(flag)
                {
                    out.push(Value::String(format!("{}={MASK}", self.mask(flag))));
                    continue;
                } else {
                    hide_value = is_secret_flag_name(arg);
                }
            }
            out.push(self.walk(item));
        }
        Value::Array(out)
    }

    fn mask(&self, text: &str) -> String {
        orbist_trace::skip!("Pure text masking of secrets; the text is not traced");
        let mut spans: Vec<(usize, usize)> = self
            .matcher
            .find_overlapping_iter(text)
            .map(|found| (found.start(), found.end()))
            .collect();
        spans.sort_unstable();
        let mut masked = String::new();
        let mut copied = 0;
        for (start, end) in spans {
            if start >= copied {
                masked.push_str(&text[copied..start]);
                masked.push_str(MASK);
            }
            copied = copied.max(end);
        }
        masked.push_str(&text[copied..]);
        scrub_url_userinfo(&ToolRedaction::default().scrub_text(&masked))
    }
}

pub(crate) fn scrub_unregistered(text: &str) -> String {
    orbist_trace::skip!("Pure credential scrubbing over text without recording it");
    scrub_url_userinfo(&ToolRedaction::default().scrub_text(text))
}

fn is_secret_flag_name(flag: &str) -> bool {
    matches!(flag, "-u" | "--user" | "--proxy-user")
        || flag.strip_prefix("--").is_some_and(|name| {
            matches!(name, "passphrase" | "signing-key" | "access-key") || is_secret_name(name)
        })
}

fn scrub_url_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((prefix, url)) = rest.split_once("://") {
        out.push_str(prefix);
        out.push_str("://");
        let end = url
            .find(['/', '?', '#', ' ', '\t', '\n', '\r', '"', '\''])
            .unwrap_or(url.len());
        let (authority, tail) = url.split_at(end);
        if let Some((_, host)) = authority.rsplit_once('@') {
            out.push_str(MASK);
            out.push('@');
            out.push_str(host);
        } else {
            out.push_str(authority);
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

fn is_secret_name(key: &str) -> bool {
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
    let mut candidate = key.to_owned();
    let mut n = 2;
    while map.contains_key(&candidate) {
        candidate = format!("{key} {n}");
        n += 1;
    }
    map.insert(candidate, value);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mask_unregistered_arguments_and_url_credentials() -> Result<(), BuildError> {
        let scrub = Scrubber::new([])?;
        let args = json!([
            "run",
            "--token=hidden",
            "--api-key",
            "hidden",
            "https://user:hidden@local/path"
        ]);
        assert_eq!(
            scrub.value(&args).value(),
            &json!([
                "run",
                "--token=[masked]",
                "--api-key",
                MASK,
                "https://[masked]@local/path"
            ])
        );
        Ok(())
    }

    #[test]
    fn mask_credentials_and_keep_colliding_keys() -> Result<(), BuildError> {
        let scrub = Scrubber::new(["alpha".into(), "beta".into(), "phabet".into()])?;
        let clean = scrub.value(&json!({
            "alpha": 1, "beta": 2, "message": "alphabet",
            "credentials": {"nested": "hidden"}, "api-key": 123,
            "headers": "Authorization: Bearer hidden\r\nCookie: hidden\nOK",
        }));
        assert_eq!(
            clean.value(),
            &json!({
                "[masked]": 1, "[masked] 2": 2, "message": MASK,
                "credentials": MASK, "api-key": MASK,
                "headers": "Authorization: [redacted]\r\nCookie: [redacted]\nOK",
            })
        );
        Ok(())
    }
}
