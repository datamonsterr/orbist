const VENDOR_DOMAINS: [&str; 9] = [
    "accounts.google.com",
    "antigravity.google",
    "claude.ai",
    "claude.com",
    "anthropic.com",
    "openai.com",
    "chatgpt.com",
    "auth.openai.com",
    "github.com",
];

#[must_use]
pub fn mask_account(account: &str) -> String {
    orbist_trace::skip!("mask_account is a pure read over its arguments and records nothing");
    if let Some((local, domain)) = account.split_once('@') {
        let prefix: String = local.chars().take(1).collect();
        return format!("{prefix}***@{domain}");
    }
    if account.starts_with("system-")
        && account.len() <= 32
        && account
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return account.to_owned();
    }
    let prefix: String = account.chars().take(3).collect();
    format!("{prefix}***")
}

#[must_use]
pub fn vendor_url(text: &str) -> Option<String> {
    orbist_trace::skip!("Pure link filter");
    text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
        .filter_map(|token| token.find("https://").map(|at| &token[at..]))
        .map(|link| link.trim_end_matches(['.', ',', ')', ']', ';']))
        .find(|link| {
            let rest = &link["https://".len()..];
            let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
            let host = host
                .split(':')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            !rest
                .split(['/', '?', '#'])
                .next()
                .unwrap_or_default()
                .contains('@')
                && VENDOR_DOMAINS.iter().any(|domain| {
                    host == *domain
                        || host
                            .strip_suffix(domain)
                            .is_some_and(|prefix| prefix.ends_with('.'))
                })
        })
        .map(str::to_owned)
}

#[must_use]
pub fn is_vendor_url(url: &str) -> bool {
    orbist_trace::skip!("Pure link check");
    vendor_url(url).as_deref() == Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_vendor_links_may_be_opened() {
        assert!(is_vendor_url("https://claude.ai/oauth/authorize?x=1"));
        assert!(is_vendor_url("https://auth.openai.com/codex/device"));
        assert!(is_vendor_url("https://github.com/login/device"));
        for refused in [
            "http://claude.ai/oauth",
            "https://claude.ai.evil.example/oauth",
            "https://claude.ai@evil.example/oauth",
            "https://github.com.evil.example/login/device",
            "file:///etc/passwd https://claude.ai/",
            "https://claude.ai/ x",
            "javascript:alert(1)//https://claude.ai/",
            "",
        ] {
            assert!(!is_vendor_url(refused), "{refused}");
        }
    }

    #[test]
    fn accounts_are_masked() {
        assert_eq!(mask_account("person@example.com"), "p***@example.com");
        assert_eq!(mask_account("claude-1"), "cla***");
        assert_eq!(mask_account("system-codex"), "system-codex");
    }
}
