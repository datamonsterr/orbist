#![allow(clippy::unwrap_used)]
#[path = "support/tls.rs"]
mod tls;

use orbist_engine::execution::{
    Scrubber,
    provider::{Https, Transport, decode},
};
use orbist_system1::{Answer, Failure, Spend};
use secrecy::SecretString;
use serde_json::{Value, json};
use tls::Server;

fn body(model: &str) -> orbist_engine::execution::Scrubbed {
    let fields =
        json!({"model":model,"prompt":"{\"choose\":{\"subject\":\"s\",\"ids\":[\"a\",\"b\"]}}"});
    Scrubber::new([]).unwrap().value(&fields)
}

fn key() -> SecretString {
    SecretString::from("sk-test-key")
}

fn ok(text: &str) -> (u16, Vec<(&'static str, String)>, String) {
    (200, vec![], text.to_owned())
}

#[test]
fn post_to_a_trusted_https_endpoint_with_bearer_and_chat_shape() {
    let server = Server::start(vec![ok(r#"{"id":"gen-1","choices":[]}"#)]);
    let mut https = Https::trusting(&server.ca).unwrap();
    let reply = https
        .post(
            &server.url("/api/v1/chat/completions"),
            &key(),
            &body("m1"),
            5000,
            4096,
        )
        .unwrap();
    assert_eq!(reply["id"], "gen-1");
    let seen = server.finish();
    assert_eq!(seen.len(), 1);
    let head = seen[0].head.to_ascii_lowercase();
    assert!(head.starts_with("post /api/v1/chat/completions "));
    assert!(head.contains("authorization: bearer sk-test-key"));
    let sent: Value = serde_json::from_str(&seen[0].body).unwrap();
    assert_eq!(sent["model"], "m1");
    assert_eq!(sent["response_format"]["type"], "json_object");
    assert!(
        sent["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("\"choose\"")
    );
}

#[test]
fn google_destinations_use_the_api_key_header_and_contents_shape() {
    let server = Server::start(vec![ok("{}")]);
    let mut https = Https::trusting(&server.ca).unwrap();
    https
        .post(
            &server.url("/v1beta/models/g:generateContent"),
            &key(),
            &body("g"),
            5000,
            4096,
        )
        .unwrap();
    let seen = server.finish();
    let head = seen[0].head.to_ascii_lowercase();
    assert!(head.contains("x-goog-api-key: sk-test-key"));
    assert!(!head.contains("authorization"));
    let sent: Value = serde_json::from_str(&seen[0].body).unwrap();
    assert_eq!(
        sent["generationConfig"]["responseMimeType"],
        "application/json"
    );
    assert!(sent["contents"][0]["parts"][0]["text"].is_string());
}

#[test]
fn refuse_untrusted_certificates() {
    let server = Server::start(vec![ok("{}")]);
    let mut https = Https::default();
    let result = https.post(&server.url("/x"), &key(), &body("m"), 5000, 4096);
    assert_eq!(result, Err(Failure::Unavailable));
    assert!(server.finish().is_empty());
}

#[test]
fn refuse_plain_http() {
    let mut https = Https::default();
    let result = https.post("http://127.0.0.1:9/x", &key(), &body("m"), 1000, 4096);
    assert_eq!(result, Err(Failure::Unavailable));
}

#[test]
fn never_follow_redirects() {
    let server = Server::start(vec![(
        302,
        vec![("Location", "https://localhost:1/steal".into())],
        String::new(),
    )]);
    let mut https = Https::trusting(&server.ca).unwrap();
    let result = https.post(&server.url("/x"), &key(), &body("m"), 5000, 4096);
    assert_eq!(result, Err(Failure::Unavailable));
    assert_eq!(server.finish().len(), 1);
}

#[test]
fn enforce_the_response_size_limit() {
    let reply = json!({"padding":"x".repeat(300)}).to_string();
    let server = Server::start(vec![ok(&reply), ok(&reply)]);
    let mut https = Https::trusting(&server.ca).unwrap();
    assert!(
        https
            .post(&server.url("/x"), &key(), &body("m"), 5000, 4096)
            .is_ok()
    );
    let result = https.post(&server.url("/x"), &key(), &body("m"), 5000, 100);
    assert!(result.is_err());
    server.finish();
}

#[test]
fn map_authentication_and_server_failures() {
    let server = Server::start(vec![
        (401, vec![], "{}".into()),
        (500, vec![], "{}".into()),
        ok("not json"),
    ]);
    let mut https = Https::trusting(&server.ca).unwrap();
    let mut call = || https.post(&server.url("/x"), &key(), &body("m"), 5000, 4096);
    assert_eq!(call(), Err(Failure::Denied));
    assert_eq!(call(), Err(Failure::Unavailable));
    assert_eq!(call(), Err(Failure::Invalid));
    server.finish();
}

fn decoded(reply: &Value) -> (Result<Answer, Failure>, Spend) {
    let mut spend = Spend::default();
    (decode(reply, &mut spend), spend)
}

#[test]
fn decode_openrouter_chat_completion() {
    let reply = json!({
        "id":"gen-1","provider":"x","model":"m","object":"chat.completion","created":1,
        "choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"{\"choice\":\"b\"}"}}],
        "usage":{"prompt_tokens":120,"completion_tokens":7,"total_tokens":127,"cost":0.000_042}
    });
    let (answer, spend) = decoded(&reply);
    assert_eq!(answer, Ok(Answer::Choice("b".into())));
    assert_eq!(
        spend,
        Spend {
            input: Some(120),
            output: Some(7),
            usd_micros: Some(42)
        }
    );
}

#[test]
fn decode_cloudflare_workers_ai_string_and_object_responses() {
    let text = json!({
        "result":{"response":"{\"skills\":[\"rust\"]}","usage":{"prompt_tokens":30,"completion_tokens":5,"total_tokens":35}},
        "success":true,"errors":[],"messages":[]
    });
    let (answer, spend) = decoded(&text);
    assert_eq!(answer, Ok(Answer::Skills(vec!["rust".into()])));
    assert_eq!(
        (spend.input, spend.output, spend.usd_micros),
        (Some(30), Some(5), None)
    );
    let object = json!({"result":{"response":{"spans":[{"start":0,"end":2}]}},"success":true});
    assert_eq!(
        decoded(&object).0,
        Ok(Answer::Spans(std::iter::once(0..2).collect()))
    );
}

#[test]
fn decode_cloudflare_openai_compatible_endpoint() {
    let reply = json!({
        "id":"chatcmpl-1","object":"chat.completion",
        "choices":[{"message":{"role":"assistant","content":" {\"choice\":\"a\"} "}}],
        "usage":{"prompt_tokens":9,"completion_tokens":3}
    });
    assert_eq!(decoded(&reply).0, Ok(Answer::Choice("a".into())));
}

#[test]
fn decode_google_gemini_generate_content() {
    let reply = json!({
        "candidates":[{"content":{"role":"model","parts":[{"text":"{\"choice\":\"a\"}"}]},"finishReason":"STOP","index":0}],
        "usageMetadata":{"promptTokenCount":44,"candidatesTokenCount":6,"totalTokenCount":50},
        "modelVersion":"gemini"
    });
    let (answer, spend) = decoded(&reply);
    assert_eq!(answer, Ok(Answer::Choice("a".into())));
    assert_eq!((spend.input, spend.output), (Some(44), Some(6)));
}

#[test]
fn decode_rejects_malformed_and_empty_replies() {
    for reply in [
        json!({}),
        json!({"choices":[{"message":{"content":"plain words"}}]}),
        json!({"choices":[{"message":{"content":null}}]}),
        json!({"candidates":[{"content":{"parts":[]}}]}),
        json!({"result":{"response":42}}),
        json!({"choices":[{"message":{"content":"{\"choice\":\"a\",\"extra\":1}"}}]}),
    ] {
        assert_eq!(decoded(&reply).0, Err(Failure::Invalid), "{reply}");
    }
}
