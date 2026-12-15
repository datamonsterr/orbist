use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

const REDACTED: &str = "[redacted]";
static KEY: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)password|passwd|passphrase|secret|credential|authorization|cookie|private.?key|api.?key|access.?key|signing.?key|token$|^key$|^auth$|^env(ironment)?$|^headers$|^pwd$|^bearer$|^signature$",
    )
});
static SECRET: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(
        r#"(?ix)
    -----BEGIN[^\n]*PRIVATE\s+KEY
    | [a-z][a-z0-9+.-]*://[^\s]*(@|\?)
    | (?:bearer|basic)\s+\S+
    | (?:sk-|rk-|gh[pousr]_|github_pat_|glpat-|xox[baprs]-|AIza|AKIA|ASIA|npm_|hf_|ya29\.)[a-z0-9_-]{4,}
    | eyJ[\w-]+\.[\w-]+\.[\w-]+
    | (?:auth(?:orization)?|password|passwd|passphrase|pwd|secret|credential|token|cookie|key|signature)["']?\s*(?:[:=]|\s+\S)
    | \b(?-i:[A-Z_][A-Z_0-9]*)\s*=
    "#,
    )
});

fn matches(pattern: &Result<Regex, regex::Error>, s: &str) -> bool {
    pattern.as_ref().map_or(true, |re| re.is_match(s))
}

pub fn text(s: &str) -> &str {
    if s.len() > 8192 {
        "[truncated]"
    } else if matches(&SECRET, s) {
        REDACTED
    } else {
        s
    }
}

pub fn scrub(fields: &mut Value) {
    if !fields.is_object() || !visit(fields, 0, &mut 32768) {
        *fields = json!({"truncated":true});
    }
}

fn visit(value: &mut Value, depth: usize, budget: &mut usize) -> bool {
    if depth > 12 || *budget < 32 {
        return false;
    }
    *budget -= 32;
    match value {
        Value::String(s) => {
            let safe = text(s);
            if safe.len() > *budget {
                return false;
            }
            *budget -= safe.len();
            if safe != s {
                *s = safe.to_owned();
            }
            true
        }
        Value::Array(values) => values.iter_mut().all(|v| visit(v, depth + 1, budget)),
        Value::Object(map) => {
            map.retain(|key, _| key.len() <= 256 && text(key) == key);
            map.iter_mut().all(|(key, v)| {
                if key.len() > *budget {
                    return false;
                }
                *budget -= key.len();
                if matches(&KEY, key) {
                    *v = Value::from(REDACTED);
                }
                visit(v, depth + 1, budget)
            })
        }
        _ => true,
    }
}

#[test]
fn credentials() {
    let mut fields = json!({
        "nested":[{"apiKey":"planted", "refresh_token":"planted", "env":{"A":"planted"}}],
        "ghp_planted":"planted",
        "chat":[
            "paste (sk-proj-planted) here", "prefix:github_pat_planted",
            "https://me:planted@host", "https://host/?sig=planted",
            "Authorization: Basic planted", "bearer planted",
            "run --password planted", "export ANY_VAR=planted",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nplanted\n-----END OPENSSH PRIVATE KEY-----",
            "eyJhbGciOi.planted.planted", "Cookie: session=planted"
        ],
        "normal": "retry running tests", "count":42
    });
    scrub(&mut fields);
    assert!(!fields.to_string().contains("planted"));
    assert_eq!(fields["normal"], "retry running tests");
    assert_eq!(fields["count"], 42);
}

#[test]
fn bounds() {
    let mut fields = json!({"chat":"🦀".repeat(3000)});
    scrub(&mut fields);
    assert_eq!(fields["chat"], "[truncated]");
    let mut fields = json!({"items":vec![1;2000]});
    scrub(&mut fields);
    assert_eq!(fields, json!({"truncated":true}));
}
