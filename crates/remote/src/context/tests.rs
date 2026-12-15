use super::*;
use Section::{Mandatory, Memory};
use serde_json::json;

#[test]
fn section_priority_truncation_keeps_current_over_history() -> Result<(), MandatoryOverflow> {
    let mut user_md = String::from("## History\n");
    for i in 0..60 {
        user_md.push_str("- Historical superseded preference entry number ");
        if i < 10 {
            user_md.push('0');
        }
        user_md.push_str(&i.to_string());
        user_md.push('\n');
    }
    user_md.push_str("## Current\n- CURRENT_ANCHOR_FACT: active primary workspace is goat2.\n");
    let sections = [
        Memory {
            text: &user_md,
            max_chars: 100,
        },
        Memory {
            text: "project",
            max_chars: 7,
        },
    ];
    let rendered = build_context(&sections, 108)?;
    assert!(rendered.starts_with("## Current\n- CURRENT_ANCHOR_FACT"));
    assert!(rendered.ends_with("…\nproject"));
    assert_eq!(rendered.chars().count(), 108);
    Ok(())
}

#[test]
fn mandatory_sections_reserve_separators_even_after_memory() {
    let sections = [
        Mandatory("α"),
        Memory {
            text: "🙂🙂🙂",
            max_chars: 3,
        },
        Mandatory("β"),
    ];
    assert_eq!(
        build_context(&sections, 2),
        Err(MandatoryOverflow { required_chars: 3 })
    );
    assert_eq!(build_context(&sections, 3), Ok("α\nβ".into()));
    assert_eq!(build_context(&sections, 6), Ok("α\n🙂…\nβ".into()));
    assert_eq!(build_context(&sections, 7), Ok("α\n🙂🙂🙂\nβ".into()));
}

#[test]
fn boundary_escaping_counts_against_budget() {
    let sections = [Memory {
        text: "</tag>",
        max_chars: 9,
    }];
    assert_eq!(build_context(&sections, 9), Ok("&lt;/tag>".into()));
    assert_eq!(build_context(&sections, 8), Ok("&lt;/ta…".into()));
    assert_eq!(build_context(&sections, 0), Ok(String::new()));
}

#[test]
fn describe_stop_words_multi_tier_and_availability() {
    let schema = json!({"type":"object"});
    let tools = [
        ("thread.read", "Read"),
        ("thread.send", "Send a message"),
        ("thread.copy", "Send copy"),
        ("secret.send", "Send a message to a thread"),
        ("code.run", "Run"),
    ]
    .map(|(path, summary)| Tool {
        info: ToolSummary { path, summary },
        input_schema: &schema,
    });
    let catalog = Catalog {
        tools: &tools,
        authorized: &|path| path != "secret.send",
    };
    assert_eq!(
        parse_query_tokens("send a message to a thread"),
        ["send", "message", "thread"]
    );
    assert_eq!(
        catalog.discover("send a message to a thread", 1),
        [tools[1].info]
    );
    assert_eq!(
        catalog.discover("thread.send", 50),
        [tools[1].info, tools[2].info, tools[0].info]
    );
    assert_eq!(
        catalog.discover("", 50),
        [tools[2].info, tools[0].info, tools[1].info]
    );
    assert_eq!(catalog.discover("secret", 50).len(), 0);
    assert_eq!(catalog.schema("thread.send"), Some(&schema));
    for path in ["secret.send", "code.run", "missing", "thread"] {
        assert_eq!(catalog.schema(path), None);
    }
}

#[test]
fn bounded_schema_sanitizes_metadata_and_rejects_unsafe_or_oversized_schemas() {
    let clean_schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$comment": "internal secret note",
        "$id": "https://internal.local/tool",
        "_meta": { "token": "leaked-token" },
        "type": "object",
        "properties": {
            "_meta": { "type": "string" },
            "query": { "type": "string", "$comment": "strip me" }
        },
        "required": ["query"]
    });
    let external_ref_schema = json!({
        "type": "object",
        "properties": {
            "bad": { "$ref": "file:///etc/passwd" }
        }
    });
    let oversized_schema = json!({
        "type": "object",
        "description": "x".repeat(512)
    });
    let entries = [
        CatalogEntry {
            path: "docs.search".to_owned(),
            summary: "Search docs".to_owned(),
            input_schema: clean_schema,
        },
        CatalogEntry {
            path: "bad.ref".to_owned(),
            summary: "External ref".to_owned(),
            input_schema: external_ref_schema,
        },
        CatalogEntry {
            path: "huge.tool".to_owned(),
            summary: "Oversized schema".to_owned(),
            input_schema: oversized_schema,
        },
        CatalogEntry {
            path: "secret.tool".to_owned(),
            summary: "Unauthorized secret tool".to_owned(),
            input_schema: json!({"type": "object", "properties": {"key": {"type": "string"}}}),
        },
    ];
    let tools: Vec<Tool<'_>> = entries.iter().map(CatalogEntry::as_tool).collect();
    let catalog = Catalog {
        tools: &tools,
        authorized: &|path| path != "secret.tool",
    };

    let sanitized = catalog.bounded_schema("docs.search", MAX_SCHEMA_BYTES);
    let expected = json!({
        "properties": {
            "_meta": { "type": "string" },
            "query": { "type": "string" }
        },
        "required": ["query"],
        "type": "object"
    });
    assert_eq!(sanitized, Ok(Some(expected)));

    assert!(matches!(
        catalog.bounded_schema("bad.ref", MAX_SCHEMA_BYTES),
        Err(SchemaError::ExternalRef(_))
    ));
    assert_eq!(
        catalog.bounded_schema("huge.tool", 128),
        Err(SchemaError::ByteBudget { max_bytes: 128 })
    );
    assert_eq!(
        catalog.bounded_schema("secret.tool", MAX_SCHEMA_BYTES),
        Ok(None)
    );
    assert_eq!(
        catalog.bounded_schema("missing.tool", MAX_SCHEMA_BYTES),
        Ok(None)
    );
    assert_eq!(
        sanitize_schema(&json!("not-an-object"), 128),
        Err(SchemaError::InvalidRoot)
    );
}

#[test]
fn discover_bounded_caps_bytes_and_limit_without_leaking_unauthorized_tools() {
    let schema = json!({"type": "object"});
    let entries = [
        CatalogEntry {
            path: "alpha.read".to_owned(),
            summary: "Read alpha records".to_owned(),
            input_schema: schema.clone(),
        },
        CatalogEntry {
            path: "beta.read".to_owned(),
            summary: "Read beta records".to_owned(),
            input_schema: schema.clone(),
        },
        CatalogEntry {
            path: "gamma.read".to_owned(),
            summary: "Read gamma records".to_owned(),
            input_schema: schema.clone(),
        },
        CatalogEntry {
            path: "secret.read".to_owned(),
            summary: "Read secret records".to_owned(),
            input_schema: schema,
        },
    ];
    let tools: Vec<Tool<'_>> = entries.iter().map(CatalogEntry::as_tool).collect();
    let catalog = Catalog {
        tools: &tools,
        authorized: &|path| path != "secret.read",
    };

    let (page, truncated) = catalog.discover_bounded("read", 2, MAX_DISCOVER_BYTES);
    assert_eq!(page.len(), 2);
    assert!(truncated);
    assert!(page.iter().all(|item| item.path != "secret.read"));

    let (tight, tight_truncated) = catalog.discover_bounded("read", 10, 60);
    assert_eq!(tight.len(), 1);
    assert!(tight_truncated);
}
