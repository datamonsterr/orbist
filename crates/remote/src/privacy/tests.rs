use super::*;
use serde_json::json;

#[test]
fn scrub_target_drops_secret_path_and_strips_secret_auxiliary_keys() {
    let redaction = ToolRedaction::new("tok-0123456789", None);

    let mut bad_path = json!({"path": "html.render tok-0123456789", "title": "ok"});
    redaction.scrub_target(&mut bad_path);
    assert_eq!(bad_path, Value::Null);

    let mut bad_aux = json!({"path": "html.render", "apiKey": "secret-val", "title": "ok"});
    redaction.scrub_target(&mut bad_aux);
    assert_eq!(bad_aux, json!({"path": "html.render", "title": "ok"}));
}

#[test]
fn exact_needles_and_json_credentials_helpers_work() {
    let redaction = ToolRedaction::new("secret", None).with_extra_secrets(["secret-longer"]);
    let scrubbed = redaction.replace_all("prefix secret-longer and secret end");
    assert_eq!(scrubbed, "prefix [redacted] and [redacted] end");

    let mut value = serde_json::json!({
        "apiKey": "my-value",
        "token": null,
        "note": "Authorization: Bearer abcdefgh12345678",
    });
    ToolRedaction::default().scrub_value(&mut value);
    assert_eq!(value["apiKey"], REDACTED_CREDENTIAL);
    assert!(value["token"].is_null());
    assert_eq!(value["note"], "Authorization: [redacted]");
}

#[test]
fn nested_event_scrubs_keys_and_preserves_collisions() {
    let policy = ToolRedaction::from_paths("tok-123", &["/private/home".into()])
        .with_extra_secrets(["tok-123456", "other", "other", ""]);
    let mut event = json!({"innerCalls":[
        {"argsSummary":"🌐 tok-123456", "summary":"loaded /private/home/file"},
        {"other":1,"tok-123":2,"/private/home":{"AUTH":{"data":"hidden"}}},
        {"api-key":["hidden"],"Proxy-Authorization":"other","status":"completed"}
    ]});
    assert!(policy.scrub_value(&mut event));
    assert_eq!(
        event,
        json!({"innerCalls":[
            {"argsSummary":"🌐 [redacted]", "summary":"loaded <instance home>/file"},
            {"[redacted]":1,"[redacted] 2":2,"<instance home>":{"AUTH":"[redacted]"}},
            {"api-key":"[redacted]","Proxy-Authorization":"[redacted]","status":"completed"}
        ]})
    );
    assert!(!policy.scrub_value(&mut event));
}

#[test]
fn oversized_events_fail_closed() {
    let mut nested = json!("hidden");
    for _ in 0..32 {
        nested = Value::Array(vec![nested]);
    }
    for mut event in [nested, json!({"output": "x".repeat(65536)})] {
        assert!(ToolRedaction::default().scrub_value(&mut event));
        assert_eq!(event, Value::Null);
    }
}

#[test]
fn original_auth_keys_and_private_home_are_checked_before_display() {
    let policy = ToolRedaction::new("auth", Some(Path::new("/private/instance/")));
    let mut event = json!({"auth":"unknown","file":"/private/instance/config"});
    assert!(policy.scrub_value(&mut event));
    assert_eq!(
        event,
        json!({"[redacted]":"[redacted]","file":"<instance home>/config"})
    );
}
