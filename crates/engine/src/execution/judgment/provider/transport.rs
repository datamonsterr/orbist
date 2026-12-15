use crate::execution::Scrubbed;
use orbist_system1::{Answer, Failure, Spend};
use secrecy::{ExposeSecret, SecretString};
use serde_json::Value;
use std::time::Duration;

pub trait Transport {
    fn post(
        &mut self,
        destination: &str,
        key: &SecretString,
        body: &Scrubbed,
        remaining_ms: u32,
        limit: u32,
    ) -> Result<Value, Failure>;
}

pub struct Https;

fn failure(error: &ureq::Error) -> Failure {
    match error {
        ureq::Error::Timeout(_) => Failure::Timeout,
        ureq::Error::StatusCode(401 | 403) => Failure::Denied,
        _ => Failure::Unavailable,
    }
}

impl Transport for Https {
    fn post(
        &mut self,
        destination: &str,
        key: &SecretString,
        body: &Scrubbed,
        remaining_ms: u32,
        limit: u32,
    ) -> Result<Value, Failure> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .proxy(None)
            .timeout_global(Some(Duration::from_millis(remaining_ms.into())))
            .build()
            .into();
        let mut response = agent
            .post(destination)
            .header("Authorization", format!("Bearer {}", key.expose_secret()))
            .header("Content-Type", "application/json")
            .send(body.value().to_string().as_str())
            .map_err(|e| failure(&e))?;
        if !response.status().is_success() {
            return Err(Failure::Unavailable);
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(limit.into())
            .read_to_vec()
            .map_err(|e| failure(&e))?;
        serde_json::from_slice(&bytes).map_err(|_| Failure::Invalid)
    }
}

pub(super) fn decode(reply: &Value, usage: &mut Spend) -> Result<Answer, Failure> {
    let counts = &reply["usage"];
    usage.input = counts["input"]
        .as_u64()
        .or_else(|| counts["prompt_tokens"].as_u64());
    usage.output = counts["output"]
        .as_u64()
        .or_else(|| counts["completion_tokens"].as_u64());
    usage.usd_micros = counts["usd_micros"].as_u64();
    if let Some(answer) = reply.get("answer") {
        return serde_json::from_value(answer.clone()).map_err(|_| Failure::Invalid);
    }
    let text = reply["choices"][0]["message"]["content"]
        .as_str()
        .or_else(|| reply["choices"][0]["text"].as_str())
        .or_else(|| reply["result"]["response"].as_str())
        .ok_or(Failure::Invalid)?;
    serde_json::from_str(text).map_err(|_| Failure::Invalid)
}
