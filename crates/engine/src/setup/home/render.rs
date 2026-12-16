use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::Effective;

pub(crate) const INDEX: &str = ".orbist/skills.json";

fn skill_bank(plan: &Effective) -> orbist_system1::Bank {
    orbist_trace::skip!("Read skill metadata without sending instructions to the router");
    let mut bank = orbist_system1::Bank {
        version: 1,
        skills: Vec::new(),
    };
    for (path, bytes) in &plan.files {
        let Some(id) = path
            .strip_prefix("skills/")
            .and_then(|s| s.strip_suffix("/SKILL.md"))
        else {
            continue;
        };
        let Some(header) = std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| text.strip_prefix("---"))
        else {
            continue;
        };
        let Some(description) = header
            .lines()
            .take_while(|line| line.trim() != "---")
            .find_map(|line| line.strip_prefix("description:"))
        else {
            continue;
        };
        let description = description.trim().trim_matches(['"', '\'']);
        let mut keywords = vec![id.to_string()];
        keywords.extend(
            description
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|s| s.len() >= 4 && s.len() <= 64)
                .take(32)
                .map(str::to_owned),
        );
        let skill = orbist_system1::Skill {
            id: id.into(),
            category: "home".into(),
            description: description.into(),
            keywords,
        };
        let candidate = orbist_system1::Bank {
            version: 1,
            skills: vec![skill],
        };
        if candidate.validate().is_ok() {
            bank.skills.extend(candidate.skills);
        }
    }
    bank
}

pub fn render(plan: &Effective, harness: &str) -> Result<BTreeMap<String, Vec<u8>>, String> {
    orbist_trace::event!("home.render");
    let mut files = plan.files.clone();
    let mut insert = |path: &str, bytes: Vec<u8>| {
        orbist_trace::skip!("Conflicting native files are reported before deployment");
        if files.insert(path.to_owned(), bytes).is_some() {
            return Err(format!("asset conflicts with generated {path}"));
        }
        Ok(())
    };
    if plan
        .files
        .keys()
        .any(|name| name.eq_ignore_ascii_case(INDEX))
    {
        return Err("reserved skill index path".into());
    }
    if plan.system1 {
        let bank = skill_bank(plan);
        let encoded = serde_json::to_vec(&bank).map_err(|_| "invalid skill metadata")?;
        if bank.validate().is_ok() && encoded.len() <= 1_048_576 {
            insert(INDEX, encoded)?;
        }
    }
    let mut settings = json!(plan.settings);
    let mut servers = json!({});
    for (name, command) in &plan.mcp {
        servers[name] = json!({"command":command});
    }
    let mut hooks = json!({});
    if !plan.hooks.is_empty() && !matches!(harness, "codex" | "claude") {
        return Err("custom native hooks require codex or claude".into());
    }
    for (event, command) in &plan.hooks {
        hooks[event] = json!([{"hooks":[{"type":"command","command":command}]}]);
    }
    if plan.system1 && matches!(harness, "codex" | "claude") {
        let route =
            json!({"type":"command","command":format!("orbist hook {harness} UserPromptSubmit")});
        if let Some(existing) = hooks
            .pointer_mut("/UserPromptSubmit/0/hooks")
            .and_then(Value::as_array_mut)
        {
            existing.push(route);
        } else {
            hooks["UserPromptSubmit"] = json!([{"hooks":[route]}]);
        }
    }
    let encode = |v: &Value| {
        orbist_trace::skip!("Account settings serialization must not expose values");
        serde_json::to_vec_pretty(v).map_err(|_| "cannot serialize native configuration")
    };
    match harness {
        "codex" => {
            if !plan.mcp.is_empty() {
                settings["mcp_servers"] = servers;
            }
            let text = toml::to_string(&settings).map_err(|_| "invalid codex settings")?;
            insert("config.toml", text.into_bytes())?;
            if hooks != json!({}) {
                insert("hooks.json", encode(&json!({"hooks":hooks}))?)?;
            }
        }
        "claude" | "agy" | "antigravity" | "pi" => {
            if hooks != json!({}) {
                settings["hooks"] = hooks;
            }
            if !plan.mcp.is_empty() {
                let name = match harness {
                    "claude" => ".mcp.json",
                    "agy" | "antigravity" => "mcp_config.json",
                    _ => return Err("Pi needs an MCP extension for custom servers".into()),
                };
                insert(name, encode(&json!({"mcpServers":servers}))?)?;
            }
            if harness == "pi"
                && let Some(model) = settings.as_object_mut().and_then(|o| o.remove("model"))
            {
                settings["defaultModel"] = model;
            }
            insert("settings.json", encode(&settings)?)?;
        }
        _ => return Err("unsupported coding harness".into()),
    }
    Ok(files)
}
