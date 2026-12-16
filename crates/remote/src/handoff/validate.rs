use std::collections::HashSet;
use std::path::Path;

const MAX_LINK_TARGET_BYTES: usize = 4096;
const ALIAS: &str = "\u{0}alias";

const SECRET_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".azure",
    ".password-store",
    ".1password",
    "keychains",
    "keyrings",
    "wallet",
    ".git",
    "git~1",
    ".vault-token",
];
const SECRET_CONFIG_DIRS: &[&str] = &[
    "gh", "gcloud", "git", "op", "stripe", "hub", "netlify", "vercel", "sops", "age",
];
const SECRET_FILES: &[&str] = &[".netrc", "_netrc", ".git-credentials", ".npmrc", ".pypirc"];
const SECRET_PREFIXES: &[&str] = &["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "id_xmss"];
const SECRET_EXTENSIONS: &[&str] = &[
    "pem",
    "key",
    "p12",
    "pfx",
    "jks",
    "keystore",
    "kdbx",
    "ppk",
    "keychain",
    "keychain-db",
    "agekey",
];
const ENV_TEMPLATES: &[&str] = &[".env.example", ".env.sample", ".env.template"];
const CREDENTIAL_SUFFIXES: &[&[&str]] = &[
    &[".codex", "auth.json"],
    &[".claude", ".credentials.json"],
    &[".gemini", "oauth_creds.json"],
    &[".local", "share", "opencode", "auth.json"],
];

#[derive(Debug, Clone, Default)]
pub struct SensitivePathPolicy {
    _strict: (),
}

impl SensitivePathPolicy {
    #[must_use]
    pub fn blocks(&self, path: &str) -> bool {
        orbist_trace::skip!(
            "SensitivePathPolicy::blocks handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        let raw: Vec<&str> = path.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
        let stripped: Vec<String> = raw.iter().map(|s| normalize_segment(s)).collect();
        let whole: Vec<String> = raw
            .iter()
            .map(|s| s.trim_end_matches(['.', ' ']).to_lowercase())
            .collect();
        Self::blocks_parts(&stripped) || Self::blocks_parts(&whole)
    }

    fn blocks_parts(parts: &[String]) -> bool {
        orbist_trace::skip!(
            "SensitivePathPolicy::blocks_parts handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        let credential = CREDENTIAL_SUFFIXES.iter().any(|suffix| {
            parts.len() >= suffix.len()
                && parts[parts.len() - suffix.len()..]
                    .iter()
                    .map(String::as_str)
                    .eq(suffix.iter().copied())
        }) || parts.windows(3).any(|w| {
            w[0] == ".gemini"
                && w[1].starts_with("antigravity")
                && matches!(
                    w[2].as_str(),
                    "antigravity-oauth-token"
                        | "antigravity-oauth-token-unified"
                        | "jetski-standalone-oauth-token"
                )
        });
        credential
            || parts.iter().enumerate().any(|(i, seg)| {
                SECRET_DIRS.contains(&seg.as_str())
                    || (seg == ".config"
                        && parts
                            .get(i + 1)
                            .is_some_and(|next| SECRET_CONFIG_DIRS.contains(&next.as_str())))
                    || SECRET_FILES.contains(&seg.as_str())
                    || SECRET_PREFIXES.iter().any(|p| seg.starts_with(p))
                    || Path::new(seg)
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| SECRET_EXTENSIONS.contains(&e))
                    || ((seg == ".env" || seg.starts_with(".env."))
                        && !ENV_TEMPLATES.contains(&seg.as_str()))
            })
    }
}

fn normalize_segment(raw: &str) -> String {
    orbist_trace::skip!(
        "normalize_segment is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
    );
    let without_stream = raw.split(':').next().unwrap_or("");
    without_stream.trim_end_matches(['.', ' ']).to_lowercase()
}

fn fold(raw: &str) -> String {
    orbist_trace::skip!(
        "fold is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
    );
    let segment = normalize_segment(raw);
    let short_name = segment
        .split_once('~')
        .is_some_and(|(_, rest)| rest.starts_with(|c: char| c.is_ascii_digit()));
    if !segment.is_ascii() || short_name || raw.contains('\\') {
        ALIAS.to_owned()
    } else {
        segment
    }
}

pub struct LinkPaths {
    exact: HashSet<Vec<String>>,
    aliased: Vec<Vec<String>>,
}

impl LinkPaths {
    pub fn new<'a>(paths: impl IntoIterator<Item = &'a str>) -> Self {
        orbist_trace::skip!(
            "LinkPaths::new only constructs a handoff pack handling value with no transition to record"
        );
        let mut exact = HashSet::new();
        let mut aliased = Vec::new();
        for path in paths {
            let folded: Vec<String> = path.split('/').map(fold).collect();
            if folded.iter().any(|s| s == ALIAS) {
                aliased.push(folded);
            } else {
                exact.insert(folded);
            }
        }
        Self { exact, aliased }
    }

    fn contains(&self, at: &[String]) -> bool {
        orbist_trace::skip!(
            "LinkPaths::contains is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
        );
        self.exact.contains(at)
            || self.aliased.iter().any(|link| {
                link.len() == at.len()
                    && link
                        .iter()
                        .zip(at)
                        .all(|(l, a)| l == ALIAS || a == ALIAS || l == a)
            })
            || (at.iter().any(|a| a == ALIAS)
                && self.exact.iter().any(|link| {
                    link.len() == at.len() && link.iter().zip(at).all(|(l, a)| a == ALIAS || l == a)
                }))
    }
}

pub fn escapes(links: &LinkPaths, link: &str, target: &[u8]) -> bool {
    orbist_trace::skip!(
        "escapes is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
    );
    let Ok(target) = std::str::from_utf8(target) else {
        return true;
    };
    let bytes = target.as_bytes();
    if target.len() > MAX_LINK_TARGET_BYTES
        || target.is_empty()
        || target.contains(['\0', ':'])
        || target.contains('\\')
        || bytes[0] == b'/'
    {
        return true;
    }
    let mut at: Vec<String> = link.split('/').map(fold).collect();
    at.pop();
    let parts: Vec<&str> = target
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    for (i, part) in parts.iter().enumerate() {
        if *part == ".." {
            if at.pop().is_none() {
                return true;
            }
            continue;
        }
        let segment = fold(part);
        if segment.is_empty() || segment == ".git" || segment == "git~1" || segment == ALIAS {
            return true;
        }
        at.push(segment);
        if i + 1 < parts.len() && links.contains(&at) {
            return true;
        }
    }
    false
}

fn device_name(part: &str) -> bool {
    orbist_trace::skip!(
        "device_name is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
    );
    let name = part
        .split_once('.')
        .map_or(part, |(stem, _)| stem)
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    matches!(
        name.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || name
        .strip_prefix("COM")
        .or_else(|| name.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

pub fn safe_path(path: &str) -> bool {
    orbist_trace::skip!(
        "safe_path handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    !path.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !part.is_empty() && !part.ends_with(['.', ' ']) && !device_name(part))
        && !SensitivePathPolicy::default().blocks(path)
}
