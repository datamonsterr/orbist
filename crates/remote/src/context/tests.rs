use super::*;
use Section::{Mandatory, Memory};
use serde_json::json;

#[test]
fn section_priority_truncation_keeps_current_over_history() -> Result<(), MandatoryOverflow> {
    let mut user_md = String::from("## History\n");
    for i in 0..60 {
        user_md.push_str(&format!(
            "- Historical superseded preference entry number {i:02}\n"
        ));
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
    assert!(catalog.discover("secret", 50).is_empty());
    assert_eq!(catalog.schema("thread.send"), Some(&schema));
    for path in ["secret.send", "code.run", "missing", "thread"] {
        assert_eq!(catalog.schema(path), None);
    }
}
