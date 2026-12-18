use std::collections::HashSet;
use std::fmt::Display;
use std::sync::{Mutex, PoisonError};

pub const LOCALES: &[(&str, &str)] = &[
    ("English", "en"),
    ("Español", "es"),
    ("Tiếng Việt", "vi"),
    ("简体中文", "zh-Hans"),
    ("繁體中文", "zh-Hant"),
    ("日本語", "ja"),
    ("한국어", "ko"),
    ("Français", "fr"),
    ("Deutsch", "de"),
    ("Português (Brasil)", "pt-BR"),
    ("Русский", "ru"),
    ("العربية", "ar"),
];

static SHOWN: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);

pub fn choose(language: &str) {
    if let Some((_, code)) = LOCALES.iter().find(|(name, _)| *name == language) {
        rust_i18n::set_locale(code);
    }
}

#[must_use]
pub fn intern(text: &str) -> &'static str {
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let shown = shown.get_or_insert_with(HashSet::new);
    if let Some(known) = shown.get(text) {
        return known;
    }
    let kept: &'static str = Box::leak(Box::from(text));
    shown.insert(kept);
    kept
}

#[must_use]
pub fn shown(key: &str) -> &'static str {
    intern(&rust_i18n::t!(key))
}

#[must_use]
pub fn fill(pattern: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut text = String::new();
    let mut rest = pattern;
    while let Some((before, after)) = rest.split_once('{') {
        text.push_str(before);
        let filled = after.split_once('}').and_then(|(name, tail)| {
            let (_, value) = values.iter().find(|(known, _)| *known == name)?;
            Some((value.to_string(), tail))
        });
        if let Some((value, tail)) = filled {
            text.push_str(&value);
            rest = tail;
        } else {
            text.push('{');
            rest = after;
        }
    }
    text.push_str(rest);
    text
}

macro_rules! tr {
    ($key:literal) => {
        $crate::locale::intern(&rust_i18n::t!($key))
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::locale::fill(
            &rust_i18n::t!($key),
            &[$((stringify!($name), &&$value as &dyn std::fmt::Display)),+],
        )
    };
}
