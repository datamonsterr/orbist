use orbist_protocol::ProtocolVersion;
use orbist_protocol::contract::{
    Denial, Effect, Frame, HomeFeatures, Reach, SavedSessions, authorize, classify, known_push,
};
use serde_json::{Value, json};

const CHANNELS: &str = include_str!("fixtures/channels.txt");

fn request(major: u16, channel: &str, args: &Value) -> Result<Effect, Denial> {
    authorize(
        ProtocolVersion { major, minor: 0 },
        Reach::Views,
        classify(channel).ok_or(Denial::Unknown)?.0,
        channel,
        args.as_array().map_or(&[][..], Vec::as_slice),
    )
}

#[test]
fn roundtrip_contract() -> serde_json::Result<()> {
    for frame in [
        json!({"t":"invoke","id":1,"channel":"inf:task:interrupt","args":["task"]}),
        json!({"t":"push","seq":4,"channel":"inf:models:changed","payload":{"ok":true}}),
        json!({"t":"invoke","id":"save","channel":"inf:session:save-for-update","args":[]}),
        json!({"t":"result","id":1,"ok":false,"error":"unavailable"}),
        json!({"t":"result","id":"save","ok":true,"value":{"stopped":["task"]}}),
    ] {
        let mut wire = frame.clone();
        wire["future"] = json!(1);
        let decoded: Frame = serde_json::from_value(wire.clone())?;
        assert_eq!(serde_json::to_value(decoded)?, frame);
        for key in frame
            .as_object()
            .into_iter()
            .flat_map(serde_json::Map::keys)
            .filter(|key| *key != "value")
        {
            let mut incomplete = wire.clone();
            if let Some(object) = incomplete.as_object_mut() {
                object.remove(key);
            }
            assert!(
                serde_json::from_value::<Frame>(incomplete).is_err(),
                "{key}"
            );
        }
    }
    let saved: SavedSessions = serde_json::from_value(json!({"stopped":["task"],"later":123}))?;
    assert_eq!(saved.stopped, ["task"]);
    assert!(serde_json::from_value::<SavedSessions>(json!({"later":123})).is_err());
    Ok(())
}

#[test]
fn restrict_effect_reach() -> Result<(), &'static str> {
    let mut total = 0;
    for row in CHANNELS.lines().filter(|row| !row.starts_with("push ")) {
        let (labels, channel) = row.rsplit_once(' ').ok_or("missing request channel")?;
        let (effect, reach) = match labels {
            "change home" => (Effect::Change, Reach::Home),
            "change views" => (Effect::Change, Reach::Views),
            "change work" => (Effect::Change, Reach::Work),
            "read home" => (Effect::Read, Reach::Home),
            "read views" => (Effect::Read, Reach::Views),
            "read work" => (Effect::Read, Reach::Work),
            _ => return Err("invalid request effect or reach"),
        };
        for origin in [Reach::Views, Reach::Work, Reach::Home] {
            assert!(
                authorize(
                    ProtocolVersion::CURRENT,
                    origin,
                    if effect == Effect::Read {
                        Effect::Change
                    } else {
                        Effect::Read
                    },
                    channel,
                    &[]
                )
                .is_err()
            );
            let actual = authorize(ProtocolVersion::CURRENT, origin, effect, channel, &[]);
            assert_eq!(
                actual.ok(),
                (origin == reach).then_some(effect),
                "{channel} {origin:?}"
            );
        }
        total += 1;
    }
    assert_eq!(total, 464);
    assert!(request(16, "inf:unknown", &json!([])).is_err());
    Ok(())
}

#[test]
fn negotiate_named_changes() {
    let home = |capabilities, changes| HomeFeatures::new(16, capabilities, changes);
    for peer in [
        home(&["connection"], &[]),
        home(&[], &["home-update"]),
        home(&["connection"], &["home-update-extra"]),
    ] {
        assert!(!peer.can_update());
    }
    assert!(home(&["connection"], &["home-update"]).can_update());
    assert!(HomeFeatures::new(17, &["connection"], &[]).can_update());
}

#[test]
fn bound_version_exceptions() {
    for major in [14, 17] {
        assert_eq!(
            request(major, "inf:cards:list", &json!([])),
            Ok(Effect::Read)
        );
        assert_eq!(
            request(major, "inf:converse", &json!(["hello"])),
            Ok(Effect::Change)
        );
        for channel in [
            "inf:task:interrupt",
            "inf:devices:update",
            "inf:devices:update-later",
            "inf:home-update:restart",
            "inf:repos:offer-folder",
        ] {
            assert!(request(major, channel, &json!(["x"])).is_err());
        }
        assert!(
            authorize(
                ProtocolVersion { major, minor: 0 },
                Reach::Work,
                Effect::Change,
                "inf:home-update:install",
                &[]
            )
            .is_err()
        );
    }
}

#[test]
fn allow_split_view_updates() {
    for (major, older) in [(14, Denial::Peer), (17, Denial::Home)] {
        assert_eq!(
            request(major, "inf:home-update:status", &json!([])),
            Ok(Effect::Read)
        );
        for channel in ["inf:home-update:install", "inf:home-update:later"] {
            assert_eq!(request(major, channel, &json!([])), Ok(Effect::Change));
            assert!(request(major, channel, &json!([{"extra":true}])).is_err());
        }
        assert_eq!(
            request(major, "inf:home-update:install", &json!([{"now":true}])),
            Ok(Effect::Change)
        );
        assert!(
            request(
                major,
                "inf:home-update:install",
                &json!([{"allowPasswordFree":true}])
            )
            .is_ok()
        );
        assert!(request(major, "inf:home-update:install", &json!([{"now":false}])).is_err());
        assert!(request(major, "inf:home-update:later", &json!([{"now":true}])).is_err());
        assert_eq!(
            request(major, "inf:task:interrupt", &json!(["task"])),
            Err(older)
        );
    }
}

#[test]
fn constrain_split_messages() {
    for major in [14, 17] {
        assert_eq!(
            request(major, "inf:converse", &json!(["hi"])),
            Ok(Effect::Change)
        );
        for args in [
            json!([]),
            json!(["x".repeat(20_001)]),
            json!(["  "]),
            json!([{"text":"hi"}]),
            json!(["hi", []]),
            json!([{"text":"hi","images":[{}]}]),
        ] {
            assert!(request(major, "inf:converse", &args).is_err());
        }
    }
    let old = HomeFeatures::new(14, &["connection"], &[]);
    assert!(!old.hears_while_reading(16));
    assert!(old.hears_while_reading(12));
    assert!(
        HomeFeatures::new(14, &["connection"], &["messages-while-reading"]).hears_while_reading(16)
    );
    assert!(HomeFeatures::new(16, &["connection"], &[]).hears_while_reading(17));
}

#[test]
fn retain_split_reads() {
    let mut pushes = 0;
    let mut reads = 0;
    for row in CHANNELS.lines() {
        if let Some(channel) = row.strip_prefix("push ") {
            assert!(known_push(channel), "{channel}");
            pushes += 1;
        } else if let Some(channel) = row.strip_prefix("read views ") {
            for major in [14, 17] {
                assert_eq!(
                    request(major, channel, &json!([])),
                    Ok(Effect::Read),
                    "{channel}"
                );
            }
            reads += 1;
        }
    }
    assert_eq!((reads, pushes), (140, 43));
    for major in [15, 16] {
        for minor in [0, u16::MAX] {
            assert_eq!(
                authorize(
                    ProtocolVersion { major, minor },
                    Reach::Views,
                    Effect::Change,
                    "inf:task:interrupt",
                    &[json!("task")]
                ),
                Ok(Effect::Change)
            );
        }
    }
}

#[test]
fn an_older_peer_still_reads_a_plain_busy_refusal() -> serde_json::Result<()> {
    use orbist_protocol::workload::Transfer;
    #[derive(serde::Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
    enum Older {
        Blocked { id: String, reason: String },
    }
    let named = Transfer::Blocked {
        id: "move".into(),
        reason: "workspace_busy".into(),
        busy: vec!["ORB-3/1".into()],
    };
    assert!(serde_json::from_value::<Older>(serde_json::to_value(&named)?).is_err());
    let Older::Blocked { id, reason } =
        serde_json::from_value(serde_json::to_value(named.clone().for_peer(false))?)?;
    assert_eq!((id.as_str(), reason.as_str()), ("move", "workspace_busy"));
    assert_eq!(named.clone().for_peer(true), named);
    Ok(())
}

#[test]
fn extended_cards_preserve_baseline_tags_and_ignore_future_kinds() -> Result<(), serde_json::Error>
{
    use orbist_protocol::{CardKind, CardView};
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum LegacyKind {
        Question,
        Approval,
        Outcome,
    }
    #[derive(serde::Deserialize)]
    struct LegacyCard {
        kind: LegacyKind,
        lead: String,
    }

    let mut wire = json!({"id":"c", "task":"t", "kind":"question", "lead":"hello", "update":"u"});
    let mut card: CardView = serde_json::from_value(wire.clone())?;
    assert_eq!(serde_json::to_value(&card)?, wire);
    for kind in [
        CardKind::Merge,
        CardKind::Evidence,
        CardKind::Attention,
        CardKind::Consent,
        CardKind::WhatsNew,
    ] {
        card.kind = kind;
        let encoded = serde_json::to_value(&card)?;
        let baseline: LegacyCard = serde_json::from_value(encoded.clone())?;
        assert!(matches!(baseline.kind, LegacyKind::Outcome));
        assert_eq!(baseline.lead, "hello");
        assert_eq!(serde_json::from_value::<CardView>(encoded)?, card);
    }
    wire["kind"] = json!("future");
    assert_eq!(
        serde_json::from_value::<CardView>(wire.clone())?.kind,
        CardKind::Unknown
    );
    wire["kind"] = json!("outcome");
    for extension in ["future", "approval", "question"] {
        wire["card_kind"] = json!(extension);
        assert_eq!(
            serde_json::from_value::<CardView>(wire.clone())?.kind,
            CardKind::Unknown
        );
    }
    Ok(())
}

#[test]
fn version_skew_reasons_name_both_versions_and_update_side()
-> Result<(), Box<dyn std::error::Error>> {
    use orbist_protocol::{Advertisement, ProtocolError, Role, negotiate};

    let home = Advertisement::new(ProtocolVersion::CURRENT, &["connection"]);
    let older_worker = Advertisement::new(
        ProtocolVersion {
            major: 15,
            minor: 0,
        },
        &["connection"],
    );
    let newer_worker = Advertisement::new(
        ProtocolVersion {
            major: 17,
            minor: 0,
        },
        &["connection"],
    );
    let older_view = Advertisement::new(
        ProtocolVersion {
            major: 15,
            minor: 0,
        },
        &["connection"],
    );

    let worker_err = negotiate(&home, &older_worker, Role::Worker)
        .err()
        .ok_or("major 15 worker should be refused")?;
    assert!(matches!(
        worker_err,
        ProtocolError::MajorOutOfWindow {
            offered: 15,
            floor: 16,
            ceiling: 16
        }
    ));
    let worker_msg = worker_err.to_string();
    assert!(worker_msg.contains("15"), "{worker_msg}");
    assert!(worker_msg.contains("16"), "{worker_msg}");
    assert!(
        worker_msg.contains("update the remote peer"),
        "{worker_msg}"
    );

    let newer_err = negotiate(&home, &newer_worker, Role::Worker)
        .err()
        .ok_or("major 17 worker should be refused")?;
    let newer_msg = newer_err.to_string();
    assert!(newer_msg.contains("17"), "{newer_msg}");
    assert!(newer_msg.contains("16"), "{newer_msg}");
    assert!(
        newer_msg.contains("update Orbist on this computer"),
        "{newer_msg}"
    );

    let view_ok = negotiate(&home, &older_view, Role::Phone)?;
    let summary = view_ok.summary(home.version, Role::Phone);
    assert!(summary.contains("view"), "{summary}");
    assert!(summary.contains("v15.0"), "{summary}");
    assert!(summary.contains("v16.0"), "{summary}");
    Ok(())
}

#[test]
fn data_management_local_requests_roundtrip() -> serde_json::Result<()> {
    use orbist_protocol::LocalRequest;

    for request in [
        LocalRequest::ExportData {
            scopes: vec!["engine".into(), "attempts".into()],
        },
        LocalRequest::PreviewRetain {
            scope: "attempts".into(),
            older_than: 1_700_000_000,
        },
        LocalRequest::ConfirmRetain {
            scope: "attempts".into(),
            older_than: 1_700_000_000,
            confirm_scope: "attempts".into(),
            confirm_older_than: 1_700_000_000,
        },
        LocalRequest::ResetData {
            scopes: vec!["engine".into()],
            confirm_scopes: vec!["engine".into()],
        },
        LocalRequest::CheckProcess {
            pid: 1,
            scope: "task-1".into(),
        },
        LocalRequest::SetHeavyConfig {
            allowlist: vec!["cargo test".into()],
            pre_hook: Some("true".into()),
            post_hook: None,
        },
        LocalRequest::RunHeavy {
            task: "heavy".into(),
            command: "cargo test".into(),
            effect: Some("e1".into()),
        },
        LocalRequest::ServiceReport,
        LocalRequest::RunServiceAction {
            action: "restart_fsevents".into(),
            confirmed: true,
        },
    ] {
        let encoded = serde_json::to_string(&request)?;
        assert_eq!(serde_json::from_str::<LocalRequest>(&encoded)?, request);
    }
    Ok(())
}

#[test]
fn task_board_fields_default_for_older_peers_and_roundtrip() -> serde_json::Result<()> {
    use orbist_protocol::{CrewStatus, CrewView, PlanStepState, PlanStepView, RunView};

    let legacy_crew: CrewView = serde_json::from_value(json!({
        "task": "t1",
        "title": "Legacy task",
        "status": "queued",
        "note": ""
    }))?;
    assert_eq!(legacy_crew.status, CrewStatus::Queued);
    assert_eq!(legacy_crew.knowledge_used, 0);
    assert_eq!(legacy_crew.trace, None);
    assert_eq!(legacy_crew.dependencies, Vec::<String>::new());
    assert!(!legacy_crew.ready);
    assert_eq!(legacy_crew.tags, Vec::<String>::new());
    assert!(!legacy_crew.backlogged);
    assert_eq!(legacy_crew.steps, Vec::<PlanStepView>::new());
    assert_eq!(legacy_crew.copy_path, None);

    let legacy_run: RunView = serde_json::from_value(json!({
        "task": "t1",
        "status": "working",
        "detail": "",
        "account": "a1",
        "provider": "claude",
        "started": 1,
        "ended": 0,
        "tools": 8,
        "tool_limit": 8,
        "tools_held": false
    }))?;
    assert_eq!(legacy_run.directory, None);

    let rich = CrewView {
        knowledge_used: 2,
        trace: None,
        review: None,
        task: "t4".into(),
        title: "Join release".into(),
        status: CrewStatus::Blocked,
        note: "Waiting on t2, t3".into(),
        dependencies: vec!["t2".into(), "t3".into()],
        ready: false,
        tags: vec!["release".into()],
        backlogged: true,
        steps: vec![PlanStepView {
            id: "t4".into(),
            title: "Ship release".into(),
            state: PlanStepState::Waiting,
            parents: vec!["t2".into(), "t3".into()],
            tags: vec!["release".into()],
        }],
        copy_path: Some("/tmp/copies/t4".into()),
    };
    let encoded = serde_json::to_string(&rich)?;
    assert_eq!(serde_json::from_str::<CrewView>(&encoded)?, rich);
    Ok(())
}
