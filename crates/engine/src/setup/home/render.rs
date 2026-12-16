use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::Effective;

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
        if let Some(existing) = hooks["UserPromptSubmit"][0]["hooks"].as_array_mut() {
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
