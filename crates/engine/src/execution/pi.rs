use std::{fs, io, path::Path};

use secrecy::SecretString;
use serde_json::json;

use super::NativeLaunch;

#[must_use]
pub fn pi_reference(provider: &str) -> String {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use sha2::{Digest, Sha256};
    orbist_trace::skip!("Bind vault access to the exact reviewed destination");
    format!(
        "api-{}",
        URL_SAFE_NO_PAD.encode(Sha256::digest(provider.as_bytes()))
    )
}

const CUSTOM: &str = "custom";
const CUSTOM_KEY: &str = "ORBIST_PI_API_KEY";

fn endpoint(provider: &str) -> Option<&str> {
    (provider.starts_with("https://") || provider.starts_with("http://")).then_some(provider)
}

fn pi_provider(provider: &str) -> (&str, Option<&'static str>) {
    match provider {
        "Grok" => ("xai", Some("XAI_API_KEY")),
        "Kimi Code" => ("kimi-coding", Some("KIMI_API_KEY")),
        "Copilot" => ("github-copilot", Some("COPILOT_GITHUB_TOKEN")),
        "OpenCode Go" => ("opencode-go", Some("OPENCODE_API_KEY")),
        "OpenRouter" => ("openrouter", Some("OPENROUTER_API_KEY")),
        "Amazon Bedrock" => ("amazon-bedrock", Some("AWS_BEARER_TOKEN_BEDROCK")),
        other if endpoint(other).is_some() => (CUSTOM, Some(CUSTOM_KEY)),
        other => (other, None),
    }
}

#[must_use]
pub fn pi_launch(provider: &str, root: &Path, key: Option<SecretString>) -> NativeLaunch {
    let (id, variable) = pi_provider(provider);
    NativeLaunch::managed(
        "pi",
        ["--mode", "rpc", "--provider", id]
            .map(str::to_owned)
            .to_vec(),
        vec![("PI_CODING_AGENT_DIR", root.display().to_string())],
        variable.zip(key),
        root,
    )
}

pub fn prepare_pi_home(provider: &str, model: &str, root: &Path) -> io::Result<()> {
    let Some(base) = endpoint(provider) else {
        return Ok(());
    };
    fs::create_dir_all(root)?;
    let models = json!({ "providers": { CUSTOM: {
        "baseUrl": base,
        "api": "openai-completions",
        "apiKey": format!("${CUSTOM_KEY}"),
        "models": [{ "id": model }],
    } } });
    fs::write(root.join("models.json"), models.to_string())
}
