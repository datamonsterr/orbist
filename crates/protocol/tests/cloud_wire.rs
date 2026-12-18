use orbist_protocol::{
    LocalReply, LocalRequest,
    cloud::{CloudView, Id, VERSION},
};
use serde_json::{Value, json};

#[test]
fn old_and_new_watch_views_round_trip() -> serde_json::Result<()> {
    let watch = json!({"type":"watch"});
    assert_eq!(serde_json::to_value(LocalRequest::Watch)?, watch);
    let old = json!({"type":"view","body":{
        "selected":"global", "mates":[], "cards":[], "notices":[], "runs":[],
        "approvals":[], "turns":[], "decisions":[], "logins":[], "machines":[]
    }});
    let reply = serde_json::from_value::<LocalReply>(old.clone())?;
    assert_eq!(serde_json::to_value(&reply)?, old);
    let LocalReply::View(mut view) = reply else {
        unreachable!()
    };
    assert_eq!(view.cloud, None);
    let mut cloud = CloudView {
        version: VERSION,
        ..CloudView::default()
    };
    let legacy = serde_json::to_value(&cloud)?;
    assert!(legacy.get("sign_in").is_none());
    assert!(legacy.get("provider_setup").is_none());
    let decoded = serde_json::from_value::<CloudView>(legacy)?;
    assert_eq!(decoded.sign_in, None);
    assert_eq!(
        decoded.provider_setup,
        [] as [orbist_protocol::cloud::ProviderSetup; 0]
    );
    cloud.sign_in = Some(Vec::new());
    cloud.device_names.insert(Id::default(), "local".into());
    view.cloud = Some(Box::new(cloud));
    let reply = LocalReply::View(view);
    let wire = serde_json::to_string(&reply)?;
    assert_eq!(serde_json::from_str::<LocalReply>(&wire)?, reply);
    Ok(())
}

#[test]
fn change_payloads_and_read_only_queries_are_stable() -> serde_json::Result<()> {
    let destination = json!({"kind":"Docker","instance":7});
    let routes = json!({"primary":destination,"overrides":{}});
    let saved = [
        ("plan_cloud", routes.clone()),
        ("apply_cloud", json!({"id":2,"routes":routes})),
        ("resume_move", json!(2)),
        ("rollback_move", json!(2)),
        ("cleanup_source", json!({"id":2,"source":destination})),
        ("upgrade_service", json!("automatic")),
        ("sign_in", json!("google")),
        ("approve_device", json!({"device":3,"challenge":7})),
        ("revoke_device", json!(3)),
        (
            "set_sync",
            json!({"excluded":[],"retention":10,"edits":null,"secrets":null}),
        ),
        ("retry_sync", destination),
        ("resolve_sync", json!({"conflict":3,"choice":1})),
        ("preview_restore", json!({"copy":3,"proof":7})),
        ("confirm_restore", json!(2)),
        ("scan_machine", json!({"device":1,"mode":"once"})),
        (
            "edit_inventory",
            json!({"device":1,"item":2,"correction":null}),
        ),
        ("configure_inventory", json!("local")),
        (
            "start_setup",
            json!({"device":1,"template":4,"profile":"worker"}),
        ),
        ("resume_setup", json!(2)),
        ("rollback_setup", json!(2)),
        (
            "set_power",
            json!({"device":1,"wake":true,"sleep":false,"start_hour":1,"end_hour":12}),
        ),
        ("maintain", json!({"device":3,"action":"wake"})),
        ("queue_mobile", json!(4)),
        ("set_network_mode", json!("privacy")),
        (
            "export_account_kit",
            json!({"request":7,"kept_offline":true}),
        ),
        ("retire_account_kit", json!(true)),
        (
            "unlock_workspace",
            json!({"workspace":2,"method":{"account_kit":"orbist-kit-v1:abc"}}),
        ),
    ];
    for (tag, value) in saved {
        let mut wire =
            json!({"type":tag,"body":{"version":1,"workspace":1,"expected":0,"value":value}});
        if !matches!(tag, "plan_cloud" | "preview_restore") {
            wire = json!({"type":"keyed","body":{"key":"edit","request":wire}});
        }
        round_trip(&wire)?;
    }
    round_trip(&json!({"type":"cloud_status","body":1}))?;
    round_trip(&json!({"type":"request_kit_export","body":1}))?;
    round_trip(&json!({"type":"device_health","body":1}))?;
    round_trip(&json!({"type":"device_history","body":{"device":1,"offset":0,"limit":10}}))?;
    for reply_wire in [
        json!({"type":"kit_request","body":9}),
        json!({"type":"account_kit","body":"orbist-kit-v1:abc"}),
    ] {
        let reply = serde_json::from_str::<LocalReply>(&reply_wire.to_string())?;
        assert_eq!(serde_json::to_value(reply)?, reply_wire);
    }
    Ok(())
}

fn round_trip(wire: &Value) -> serde_json::Result<()> {
    let request = serde_json::from_str::<LocalRequest>(&wire.to_string())?;
    assert_eq!(serde_json::to_value(request)?, *wire);
    Ok(())
}
