use serde_json::Value;
use std::borrow::Cow;

pub enum Section<'a> {
    Mandatory(&'a str),
    Memory { text: &'a str, max_chars: usize },
}

#[derive(Debug, PartialEq, Eq)]
pub struct MandatoryOverflow {
    pub required_chars: usize,
}

pub fn build_context(
    sections: &[Section<'_>],
    max_chars: usize,
) -> Result<String, MandatoryOverflow> {
    let mut required_chars = 0;
    for section in sections {
        if let Section::Mandatory(text) = section
            && !text.is_empty()
        {
            required_chars += text.chars().count() + usize::from(required_chars > 0);
        }
    }
    let Some(mut remaining) = max_chars.checked_sub(required_chars) else {
        return Err(MandatoryOverflow { required_chars });
    };
    let mut output = String::new();
    for section in sections {
        let body = match section {
            Section::Mandatory(text) => Cow::Borrowed(*text),
            Section::Memory { text, max_chars } => {
                let separator = usize::from(required_chars > 0 || !output.is_empty());
                let budget = (*max_chars).min(remaining.saturating_sub(separator));
                if budget == 0 || text.is_empty() {
                    continue;
                }
                let memory = truncate_slot_lines(text, budget);
                remaining -= separator + memory.chars().count();
                Cow::Owned(memory)
            }
        };
        if !body.is_empty() {
            if !output.is_empty() {
                output.push('\n');
            }
            output.push_str(&body);
        }
    }
    Ok(output)
}

fn heading_level_and_title(line: &str) -> Option<(usize, &str)> {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    if rest.is_empty() || !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some((hashes, rest.trim()))
}

fn is_history_heading(line: &str) -> bool {
    let Some((level, title)) = heading_level_and_title(line) else {
        return false;
    };
    if level != 2 {
        return false;
    }
    let lower = title.to_ascii_lowercase();
    lower == "history"
        || lower.starts_with("history ")
        || lower.starts_with("history:")
        || lower.starts_with("history(")
}

fn truncate_slot_lines(text: &str, chars_budget: usize) -> String {
    let full_text = text.replace('<', "&lt;");
    if full_text.chars().count() <= chars_budget {
        return full_text;
    }
    let mut priority_lines = Vec::new();
    let mut history_lines = Vec::new();
    let mut in_history = false;
    for line in full_text.split('\n') {
        if let Some((level, _)) = heading_level_and_title(line)
            && level <= 2
        {
            in_history = is_history_heading(line);
        }
        if in_history {
            history_lines.push(line);
        } else {
            priority_lines.push(line);
        }
    }
    let mut kept = String::new();
    let mut remaining = chars_budget - 1;
    for (i, line) in priority_lines.into_iter().chain(history_lines).enumerate() {
        if remaining == 0 {
            break;
        }
        if i > 0 {
            kept.push('\n');
            remaining -= 1;
        }
        let len = line.chars().count();
        if len > remaining {
            kept.extend(line.chars().take(remaining));
            break;
        }
        kept.push_str(line);
        remaining -= len;
    }
    kept.push('…');
    kept
}

const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "do", "does", "for", "from", "get", "has",
    "have", "how", "i", "in", "into", "is", "it", "me", "my", "of", "on", "or", "our", "please",
    "show", "that", "the", "their", "them", "there", "these", "they", "this", "to", "use", "want",
    "what", "when", "where", "which", "with", "you", "your",
];
const MAX_QUERY_TOKENS: usize = 32;
fn parse_query_tokens(query: &str) -> Vec<String> {
    let mut raw_tokens = Vec::new();
    for chunk in query.split_whitespace() {
        let trimmed = chunk.trim_matches(|c: char| !c.is_alphanumeric());
        if trimmed.is_empty() {
            continue;
        }
        for part in trimmed.split(['.', '_']) {
            let cleaned = part.trim_matches(|c: char| !c.is_alphanumeric());
            if cleaned.is_empty() {
                continue;
            }
            let lower = cleaned.to_lowercase();
            if !raw_tokens.contains(&lower) {
                raw_tokens.push(lower);
                if raw_tokens.len() >= MAX_QUERY_TOKENS {
                    break;
                }
            }
        }
        if raw_tokens.len() >= MAX_QUERY_TOKENS {
            break;
        }
    }
    if raw_tokens.iter().any(|t| !STOP_WORDS.contains(&t.as_str())) {
        raw_tokens.retain(|t| !STOP_WORDS.contains(&t.as_str()));
    }
    raw_tokens
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct ToolSummary<'a> {
    pub path: &'a str,
    pub summary: &'a str,
}

pub struct Tool<'a> {
    pub info: ToolSummary<'a>,
    pub input_schema: &'a Value,
}

pub struct Catalog<'a> {
    pub tools: &'a [Tool<'a>],
    pub authorized: &'a dyn Fn(&str) -> bool,
}

impl<'a> Catalog<'a> {
    fn visible(&self) -> impl Iterator<Item = &Tool<'a>> {
        self.tools.iter().filter(|tool| {
            let path = tool.info.path;
            !path.trim().is_empty() && path != "code.run" && (self.authorized)(path)
        })
    }

    pub fn discover(&self, query: &str, limit: usize) -> Vec<ToolSummary<'a>> {
        let query = query.trim();
        let tokens = parse_query_tokens(query);
        let mut matches = Vec::new();
        for tool in self.visible() {
            let ToolSummary { path, summary } = tool.info;
            let exact = path.eq_ignore_ascii_case(query);
            let fields = format!("{path} {summary}").to_lowercase();
            let hits = tokens.iter().filter(|word| fields.contains(*word)).count();
            if query.is_empty() || exact || hits > 0 {
                matches.push((!exact, std::cmp::Reverse(hits), tool.info));
            }
        }
        matches.sort_by_key(|(other, hits, info)| (*other, *hits, info.path));
        matches
            .into_iter()
            .take(limit)
            .map(|(_, _, info)| info)
            .collect()
    }

    pub fn schema(&self, path: &str) -> Option<&'a Value> {
        self.visible()
            .find(|tool| tool.info.path == path)
            .map(|tool| tool.input_schema)
    }
}

#[cfg(test)]
mod tests;
