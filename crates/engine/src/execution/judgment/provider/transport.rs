use crate::execution::Scrubbed;
use orbist_system1::{Answer, Failure, Spend};
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};
use std::time::Duration;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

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

#[derive(Default)]
pub struct Https {
    roots: Option<Vec<Certificate<'static>>>,
}

impl Https {
    #[must_use]
    pub fn trusting(pem: &[u8]) -> Option<Self> {
        let roots: Vec<_> = ureq::tls::parse_pem(pem)
            .filter_map(|item| match item.ok()? {
                ureq::tls::PemItem::Certificate(cert) => Some(cert),
                _ => None,
            })
            .collect();
        (!roots.is_empty()).then_some(Self { roots: Some(roots) })
    }
}

const INSTRUCTION: &str = "Answer with only JSON. For choose use {\"choice\":\"<id>\"}. For skills use {\"skills\":[\"<id>\"]}. For extract use {\"spans\":[{\"start\":0,\"end\":1}]} with block numbers. The question follows.";

fn failure(error: &ureq::Error) -> Failure {
    match error {
        ureq::Error::Timeout(_) => Failure::Timeout,
        ureq::Error::StatusCode(401 | 403) => Failure::Denied,
        _ => Failure::Unavailable,
    }
}

fn gemini(destination: &str) -> bool {
    destination.contains(":generateContent")
}

fn native(destination: &str) -> bool {
    destination.contains("/ai/run/")
}

pub(super) fn shape(destination: &str, body: &Value) -> Value {
    let prompt = body["prompt"].as_str().unwrap_or_default();
    let text = format!("{INSTRUCTION}\n{prompt}");
    if gemini(destination) {
        json!({
            "contents":[{"role":"user","parts":[{"text":text}]}],
            "generationConfig":{"responseMimeType":"application/json","temperature":0}
        })
    } else if native(destination) {
        json!({"messages":[{"role":"user","content":text}],"temperature":0})
    } else {
        json!({
            "model":body["model"],
            "messages":[{"role":"user","content":text}],
            "response_format":{"type":"json_object"},
            "temperature":0
        })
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
        let mut tls = TlsConfig::builder();
        if let Some(roots) = &self.roots {
            tls = tls.root_certs(RootCerts::new_with_certs(roots));
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .proxy(None)
            .tls_config(tls.build())
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_millis(remaining_ms.into())))
            .build()
            .into();
        let request = agent
            .post(destination)
            .header("Content-Type", "application/json");
        let request = if gemini(destination) {
            request.header("x-goog-api-key", key.expose_secret())
        } else {
            request.header("Authorization", format!("Bearer {}", key.expose_secret()))
        };
        let mut response = request
            .send(shape(destination, body.value()).to_string().as_str())
            .map_err(|e| failure(&e))?;
        let status = response.status().as_u16();
        if matches!(status, 401 | 403) {
            return Err(Failure::Denied);
        }
        if !(200..300).contains(&status) {
            return Err(Failure::Unavailable);
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(u64::from(limit))
            .read_to_vec()
            .map_err(|e| failure(&e))?;
        serde_json::from_slice(&bytes).map_err(|_| Failure::Invalid)
    }
}

fn micros(dollars: &Value) -> Option<u64> {
    let value = dollars.as_f64().filter(|d| d.is_finite() && *d >= 0.0)?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some((value * 1_000_000.0).round() as u64)
}

fn reply_usage(reply: &Value, usage: &mut Spend) {
    let counts = [
        &reply["usage"],
        &reply["result"]["usage"],
        &reply["usageMetadata"],
    ]
    .into_iter()
    .find(|v| v.is_object())
    .unwrap_or(&Value::Null);
    let first = |names: &[&str]| names.iter().find_map(|n| counts[*n].as_u64());
    usage.input = first(&["input", "prompt_tokens", "promptTokenCount"]);
    usage.output = first(&["output", "completion_tokens", "candidatesTokenCount"]);
    usage.usd_micros = counts["usd_micros"]
        .as_u64()
        .or_else(|| micros(&counts["cost"]));
}

fn parse(text: &Value) -> Result<Answer, Failure> {
    match text {
        Value::String(s) => serde_json::from_str(s.trim()).map_err(|_| Failure::Invalid),
        Value::Object(_) => serde_json::from_value(text.clone()).map_err(|_| Failure::Invalid),
        _ => Err(Failure::Invalid),
    }
}

pub fn decode(reply: &Value, usage: &mut Spend) -> Result<Answer, Failure> {
    reply_usage(reply, usage);
    if let Some(answer) = reply.get("answer") {
        return serde_json::from_value(answer.clone()).map_err(|_| Failure::Invalid);
    }
    let choice = &reply["choices"][0];
    let candidate = &reply["candidates"][0]["content"]["parts"][0]["text"];
    let text = [
        &choice["message"]["content"],
        &choice["text"],
        &reply["result"]["response"],
        candidate,
    ]
    .into_iter()
    .find(|v| !v.is_null())
    .ok_or(Failure::Invalid)?;
    parse(text)
}
