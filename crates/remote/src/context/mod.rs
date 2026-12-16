use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::fmt;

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
    orbist_trace::skip!(
        "build_context is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
    );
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
    orbist_trace::skip!(
        "heading_level_and_title is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
    );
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
    orbist_trace::skip!(
        "is_history_heading is a read-only or arithmetic helper for the context schema builder; its caller records any transition"
    );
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
    orbist_trace::skip!(
        "truncate_slot_lines is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
    );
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
pub const MAX_QUERY_CHARS: usize = 500;
pub const DEFAULT_DISCOVER_LIMIT: usize = 16;
pub const MAX_DISCOVER_LIMIT: usize = 50;
pub const MAX_DISCOVER_BYTES: usize = 4_096;
pub const MAX_SCHEMA_DEPTH: usize = 32;
pub const MAX_SCHEMA_NODES: usize = 2_048;
pub const MAX_SCHEMA_BYTES: usize = 8_192;

const ALLOWED_META_SCHEMAS: &[&str] = &[
    "http://json-schema.org/draft-04/schema",
    "http://json-schema.org/draft-04/schema#",
    "http://json-schema.org/draft-06/schema",
    "http://json-schema.org/draft-06/schema#",
    "http://json-schema.org/draft-07/schema",
    "http://json-schema.org/draft-07/schema#",
    "https://json-schema.org/draft/2019-09/schema",
    "https://json-schema.org/draft/2019-09/schema#",
    "https://json-schema.org/draft/2020-12/schema",
    "https://json-schema.org/draft/2020-12/schema#",
];

const SCHEMA_MAP_KEYWORDS: &[&str] = &[
    "properties",
    "patternProperties",
    "$defs",
    "definitions",
    "dependentSchemas",
];

const SINGLE_SCHEMA_KEYWORDS: &[&str] = &[
    "additionalProperties",
    "items",
    "additionalItems",
    "contains",
    "contentSchema",
    "not",
    "if",
    "then",
    "else",
    "propertyNames",
    "unevaluatedItems",
    "unevaluatedProperties",
];

const SCHEMA_ARRAY_KEYWORDS: &[&str] = &["anyOf", "oneOf", "allOf", "prefixItems"];
const DATA_KEYWORDS: &[&str] = &["const", "enum", "default", "examples"];
const REF_KEYWORDS: &[&str] = &["$ref", "$dynamicRef", "$recursiveRef"];
const DROPPED_METADATA_KEYWORDS: &[&str] = &[
    "_meta",
    "$schema",
    "$id",
    "$anchor",
    "$dynamicAnchor",
    "$recursiveAnchor",
    "$vocabulary",
    "$comment",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaError {
    InvalidRoot,
    ExternalRef(String),
    DepthLimit,
    NodeBudget,
    ByteBudget { max_bytes: usize },
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        orbist_trace::skip!(
            "<SchemaError as fmt :: Display>::fmt only renders text for display or debug output and changes no state"
        );
        match self {
            Self::InvalidRoot => write!(f, "schema root must be a JSON object"),
            Self::ExternalRef(value) => {
                write!(f, "rejected external or unsafe schema reference: {value}")
            }
            Self::DepthLimit => write!(
                f,
                "schema nesting depth exceeded limit ({MAX_SCHEMA_DEPTH})"
            ),
            Self::NodeBudget => write!(f, "schema node budget exceeded limit ({MAX_SCHEMA_NODES})"),
            Self::ByteBudget { max_bytes } => {
                write!(f, "schema byte budget exceeded limit ({max_bytes})")
            }
        }
    }
}

impl std::error::Error for SchemaError {}

#[derive(Debug, Clone, Copy)]
struct SchemaBudget {
    max_bytes: usize,
    nodes: usize,
    bytes: usize,
}

impl SchemaBudget {
    fn new(max_bytes: usize) -> Self {
        orbist_trace::skip!(
            "SchemaBudget::new only constructs a context schema builder value with no transition to record"
        );
        Self {
            max_bytes,
            nodes: 0,
            bytes: 0,
        }
    }

    fn check_depth(depth: usize) -> Result<(), SchemaError> {
        orbist_trace::skip!(
            "SchemaBudget::check_depth is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
        );
        if depth > MAX_SCHEMA_DEPTH {
            return Err(SchemaError::DepthLimit);
        }
        Ok(())
    }

    fn charge_node(&mut self, extra_bytes: usize) -> Result<(), SchemaError> {
        orbist_trace::skip!(
            "SchemaBudget::charge_node is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
        );
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > MAX_SCHEMA_NODES {
            return Err(SchemaError::NodeBudget);
        }
        self.charge_bytes(extra_bytes)
    }

    fn charge_bytes(&mut self, extra_bytes: usize) -> Result<(), SchemaError> {
        orbist_trace::skip!(
            "SchemaBudget::charge_bytes is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
        );
        self.bytes = self.bytes.saturating_add(extra_bytes);
        if self.bytes > self.max_bytes {
            return Err(SchemaError::ByteBudget {
                max_bytes: self.max_bytes,
            });
        }
        Ok(())
    }

    fn charge_key(&mut self, key: &str) -> Result<(), SchemaError> {
        orbist_trace::skip!(
            "SchemaBudget::charge_key is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
        );
        self.charge_bytes(key.len().saturating_add(4))
    }

    fn charge_data(&mut self, value: &Value, depth: usize) -> Result<(), SchemaError> {
        orbist_trace::skip!(
            "SchemaBudget::charge_data is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
        );
        Self::check_depth(depth)?;
        match value {
            Value::Null => self.charge_bytes(4),
            Value::Bool(flag) => self.charge_bytes(if *flag { 4 } else { 5 }),
            Value::Number(num) => self.charge_bytes(num.to_string().len()),
            Value::String(text) => self.charge_bytes(text.len().saturating_add(2)),
            Value::Array(items) => {
                self.charge_node(2)?;
                for item in items {
                    self.charge_data(item, depth + 1)?;
                }
                Ok(())
            }
            Value::Object(map) => {
                self.charge_node(2)?;
                for (key, val) in map {
                    self.charge_key(key)?;
                    self.charge_data(val, depth + 1)?;
                }
                Ok(())
            }
        }
    }
}

fn contains_unsafe_ref_pattern(raw: &str) -> bool {
    orbist_trace::skip!(
        "contains_unsafe_ref_pattern is a read-only or arithmetic helper for the context schema builder; its caller records any transition"
    );
    let lower = raw.trim().to_ascii_lowercase();
    lower.contains("file://")
        || lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("://")
        || lower.contains("data:")
        || lower.contains("../")
        || lower.contains("..\\")
        || lower.contains("%2e%2e")
}

fn validate_local_ref(value: &Value) -> Result<(), SchemaError> {
    orbist_trace::skip!(
        "validate_local_ref is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
    );
    let Some(raw) = value.as_str() else {
        return Err(SchemaError::ExternalRef(value.to_string()));
    };
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || contains_unsafe_ref_pattern(trimmed)
        || (trimmed != "#" && !trimmed.starts_with("#/"))
    {
        return Err(SchemaError::ExternalRef(raw.to_owned()));
    }
    Ok(())
}

fn validate_meta_schema(value: &Value) -> Result<(), SchemaError> {
    orbist_trace::skip!(
        "validate_meta_schema is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
    );
    let Some(raw) = value.as_str() else {
        return Err(SchemaError::ExternalRef(value.to_string()));
    };
    if ALLOWED_META_SCHEMAS.contains(&raw.trim()) {
        return Ok(());
    }
    Err(SchemaError::ExternalRef(raw.to_owned()))
}

fn sort_json_keys(value: &Value, depth: usize) -> Value {
    orbist_trace::skip!(
        "sort_json_keys is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
    );
    if depth > MAX_SCHEMA_DEPTH {
        return value.clone();
    }
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by_key(|(left, _)| *left);
            let mut out = Map::with_capacity(entries.len());
            for (key, val) in entries {
                out.insert(key.clone(), sort_json_keys(val, depth + 1));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| sort_json_keys(item, depth + 1))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn sanitize_unknown_value(
    value: &Value,
    depth: usize,
    budget: &mut SchemaBudget,
) -> Result<Value, SchemaError> {
    orbist_trace::skip!(
        "sanitize_unknown_value is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
    );
    SchemaBudget::check_depth(depth)?;
    match value {
        Value::Object(map) => {
            budget.charge_node(2)?;
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by_key(|(left, _)| *left);
            let mut out = Map::with_capacity(entries.len());
            for (key, val) in entries {
                if REF_KEYWORDS.contains(&key.as_str()) && val.is_string() {
                    validate_local_ref(val)?;
                } else if key == "$schema" && val.is_string() {
                    validate_meta_schema(val)?;
                    continue;
                } else if key == "_meta" {
                    continue;
                }
                budget.charge_key(key)?;
                out.insert(key.clone(), sanitize_unknown_value(val, depth + 1, budget)?);
            }
            Ok(Value::Object(out))
        }
        Value::Array(items) => {
            budget.charge_node(2)?;
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(sanitize_unknown_value(item, depth + 1, budget)?);
            }
            Ok(Value::Array(out))
        }
        scalar => {
            budget.charge_data(scalar, depth)?;
            Ok(scalar.clone())
        }
    }
}

fn sanitize_schema_node(
    node: &Value,
    depth: usize,
    budget: &mut SchemaBudget,
) -> Result<Value, SchemaError> {
    orbist_trace::skip!(
        "sanitize_schema_node is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
    );
    SchemaBudget::check_depth(depth)?;
    let Some(obj) = node.as_object() else {
        return sanitize_unknown_value(node, depth, budget);
    };
    budget.charge_node(2)?;
    let mut entries: Vec<(&String, &Value)> = obj.iter().collect();
    entries.sort_by_key(|(left, _)| *left);
    let mut out = Map::with_capacity(entries.len());
    for (key, val) in entries {
        if key == "$schema" {
            validate_meta_schema(val)?;
            continue;
        }
        if DROPPED_METADATA_KEYWORDS.contains(&key.as_str()) || (key == "id" && val.is_string()) {
            continue;
        }
        if REF_KEYWORDS.contains(&key.as_str()) {
            validate_local_ref(val)?;
            budget.charge_key(key)?;
            budget.charge_data(val, depth + 1)?;
            out.insert(key.clone(), val.clone());
            continue;
        }
        budget.charge_key(key)?;
        let cleaned = match key.as_str() {
            k if DATA_KEYWORDS.contains(&k) => {
                budget.charge_data(val, depth + 1)?;
                sort_json_keys(val, depth + 1)
            }
            k if SCHEMA_MAP_KEYWORDS.contains(&k) => {
                if let Some(map) = val.as_object() {
                    budget.charge_node(2)?;
                    let mut props: Vec<(&String, &Value)> = map.iter().collect();
                    props.sort_by_key(|(left, _)| *left);
                    let mut cleaned_map = Map::with_capacity(props.len());
                    for (prop_name, child) in props {
                        budget.charge_key(prop_name)?;
                        cleaned_map.insert(
                            prop_name.clone(),
                            sanitize_schema_node(child, depth + 1, budget)?,
                        );
                    }
                    Value::Object(cleaned_map)
                } else {
                    sanitize_unknown_value(val, depth + 1, budget)?
                }
            }
            k if SINGLE_SCHEMA_KEYWORDS.contains(&k) => {
                if let Some(items) = val.as_array() {
                    budget.charge_node(2)?;
                    let mut cleaned_items = Vec::with_capacity(items.len());
                    for item in items {
                        cleaned_items.push(sanitize_schema_node(item, depth + 1, budget)?);
                    }
                    Value::Array(cleaned_items)
                } else {
                    sanitize_schema_node(val, depth + 1, budget)?
                }
            }
            k if SCHEMA_ARRAY_KEYWORDS.contains(&k) => {
                if let Some(items) = val.as_array() {
                    budget.charge_node(2)?;
                    let mut cleaned_items = Vec::with_capacity(items.len());
                    for item in items {
                        cleaned_items.push(sanitize_schema_node(item, depth + 1, budget)?);
                    }
                    Value::Array(cleaned_items)
                } else {
                    sanitize_unknown_value(val, depth + 1, budget)?
                }
            }
            _ => sanitize_unknown_value(val, depth + 1, budget)?,
        };
        out.insert(key.clone(), cleaned);
    }
    Ok(Value::Object(out))
}

pub fn sanitize_schema(schema: &Value, max_bytes: usize) -> Result<Value, SchemaError> {
    orbist_trace::skip!(
        "sanitize_schema is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
    );
    if !schema.is_object() {
        return Err(SchemaError::InvalidRoot);
    }
    let cap = max_bytes.min(MAX_SCHEMA_BYTES);
    let mut budget = SchemaBudget::new(cap);
    let cleaned = sanitize_schema_node(schema, 0, &mut budget)?;
    let serialized_len = cleaned.to_string().len();
    if serialized_len > cap {
        return Err(SchemaError::ByteBudget { max_bytes: cap });
    }
    Ok(cleaned)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub path: String,
    pub summary: String,
    pub input_schema: Value,
}

impl CatalogEntry {
    #[must_use]
    pub fn as_tool(&self) -> Tool<'_> {
        orbist_trace::skip!(
            "CatalogEntry::as_tool is a read-only or arithmetic helper for the context schema builder; its caller records any transition"
        );
        Tool {
            info: ToolSummary {
                path: &self.path,
                summary: &self.summary,
            },
            input_schema: &self.input_schema,
        }
    }
}
fn parse_query_tokens(query: &str) -> Vec<String> {
    orbist_trace::skip!(
        "parse_query_tokens is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
    );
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
        orbist_trace::skip!(
            "Catalog < 'a >::visible is a read-only or arithmetic helper for the context schema builder; its caller records any transition"
        );
        self.tools.iter().filter(|tool| {
            let path = tool.info.path;
            !path.trim().is_empty() && path != "code.run" && (self.authorized)(path)
        })
    }

    fn discover_matches(&self, query: &str) -> Vec<ToolSummary<'a>> {
        orbist_trace::skip!(
            "Catalog < 'a >::discover_matches is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
        );
        let bounded_query: String = query.trim().chars().take(MAX_QUERY_CHARS).collect();
        let query = bounded_query.as_str();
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
        matches.into_iter().map(|(_, _, info)| info).collect()
    }

    #[must_use]
    pub fn discover(&self, query: &str, limit: usize) -> Vec<ToolSummary<'a>> {
        orbist_trace::skip!(
            "Catalog < 'a >::discover is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
        );
        self.discover_matches(query)
            .into_iter()
            .take(limit.min(MAX_DISCOVER_LIMIT))
            .collect()
    }

    #[must_use]
    pub fn discover_bounded(
        &self,
        query: &str,
        limit: usize,
        max_bytes: usize,
    ) -> (Vec<ToolSummary<'a>>, bool) {
        orbist_trace::skip!(
            "Catalog < 'a >::discover_bounded is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
        );
        let capped_limit = limit.min(MAX_DISCOVER_LIMIT);
        let all = self.discover_matches(query);
        let cap = max_bytes.min(MAX_DISCOVER_BYTES);
        let mut kept = Vec::new();
        let mut used = 2usize;
        let mut truncated = false;
        for (index, item) in all.into_iter().enumerate() {
            if index >= capped_limit {
                truncated = true;
                break;
            }
            let entry_bytes = serde_json::json!({
                "path": item.path,
                "summary": item.summary,
            })
            .to_string()
            .len()
            .saturating_add(usize::from(!kept.is_empty()));
            if used.saturating_add(entry_bytes) > cap {
                truncated = true;
                break;
            }
            used = used.saturating_add(entry_bytes);
            kept.push(item);
        }
        (kept, truncated)
    }

    #[must_use]
    pub fn schema(&self, path: &str) -> Option<&'a Value> {
        orbist_trace::skip!(
            "Catalog < 'a >::schema is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
        );
        self.visible()
            .find(|tool| tool.info.path == path)
            .map(|tool| tool.input_schema)
    }

    pub fn bounded_schema(
        &self,
        path: &str,
        max_bytes: usize,
    ) -> Result<Option<Value>, SchemaError> {
        orbist_trace::skip!(
            "Catalog < 'a >::bounded_schema is a deterministic or low-level step of the context schema builder and its owning caller records the resulting state change"
        );
        self.schema(path)
            .map(|schema| sanitize_schema(schema, max_bytes))
            .transpose()
    }
}

#[cfg(test)]
mod tests;
