use std::error::Error;

use aho_corasick::{AhoCorasick, BuildError};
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

impl Scrubber {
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
            Value::Array(items) => items.iter().map(|item| self.walk(item)).collect(),
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, item)| (self.mask(key), self.walk(item)))
                    .collect::<Map<_, _>>(),
            ),
            Value::Number(number) if self.matcher.is_match(&number.to_string()) => {
                Value::String(MASK.to_owned())
            }
            other => other.clone(),
        }
    }

    fn mask(&self, text: &str) -> String {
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
        masked
    }
}
