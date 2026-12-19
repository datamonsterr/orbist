use std::collections::BTreeSet;
use std::error::Error;
use std::net::SocketAddr;
use std::str::FromStr;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use orbist_protocol::contract::{Denial, Effect, Frame, Reach, authorize, classify, known_push};
use orbist_protocol::{
    Advertisement, DeviceKey, Envelope, HOME_MAJOR, HomePin, IdentityProof, Message, NodeKey,
    PairingAccept, PairingOffer, PeerIdentity, ProtocolError, ProtocolVersion, Refusal, Role,
    TailnetId, Timestamp, Transcript, VIEW_FLOOR, negotiate,
};
use serde::Deserialize;
use serde_json::{Value, json};

const RUST_FIXTURE: &str = include_str!("fixtures/reconnect_vectors.json");
const IOS_FIXTURE: &str = include_str!(
    "../../../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/Fixtures/reconnect_vectors.json"
);

#[derive(Deserialize)]
struct Vectors {
    schema: String,
    pinned_identity: PinnedIdentityVectors,
    framing: FramingVectors,
    path_precedence: PathPrecedenceVectors,
    cursor_and_generation: CursorAndGenerationVectors,
}

#[derive(Deserialize)]
struct PinnedIdentityVectors {
    expected_pin: String,
    wrong_pin: String,
    valid_join_links: Vec<ValidJoinLink>,
    refused_join_links: Vec<RefusedJoinLink>,
    refused_addresses: Vec<String>,
    ed25519_proof: Ed25519ProofVector,
}

#[derive(Deserialize)]
struct ValidJoinLink {
    link: String,
    expected_pin: String,
    expected_code: String,
    expected_addresses: Vec<String>,
    expected_routes: Vec<String>,
}

#[derive(Deserialize)]
struct RefusedJoinLink {
    link: String,
    error_kind: String,
}

#[derive(Deserialize)]
struct Ed25519ProofVector {
    secret_byte: u8,
    nonce_byte: u8,
    wrong_nonce_byte: u8,
    node_key: String,
    tailnet_id: String,
    wrong_tailnet_id: String,
    device_name: String,
    role: Role,
    wrong_role: Role,
    home_address: String,
    offer_id_byte: u8,
    offer_secret_byte: u8,
    expires_at: u64,
}

#[derive(Deserialize)]
struct FramingVectors {
    max_frame_bytes: usize,
    contract_frames: ContractFrameVectors,
    frame_parts: FramePartsVectors,
    utf8_byte_limits: Vec<Utf8LimitCase>,
    protocol_window: ProtocolWindowVectors,
}

#[derive(Deserialize)]
struct ContractFrameVectors {
    valid: Vec<ValidContractFrame>,
    refused_wire: Vec<RefusedWireFrame>,
    refused_payload_decode: Vec<RefusedPayloadFrame>,
}

#[derive(Deserialize)]
struct ValidContractFrame {
    name: String,
    raw: String,
    kind: String,
    channel: Option<String>,
}

#[derive(Deserialize)]
struct RefusedWireFrame {
    name: String,
    raw: String,
}

#[derive(Deserialize)]
struct RefusedPayloadFrame {
    raw: String,
    channel: String,
}

#[derive(Deserialize)]
struct FramePartsVectors {
    valid: Vec<ValidPartsCase>,
    refused: Vec<RefusedPartsCase>,
}

#[derive(Deserialize)]
struct ValidPartsCase {
    header: Option<String>,
    pieces: Vec<String>,
    expected: String,
    expected_utf8_bytes: usize,
}

#[derive(Deserialize)]
struct RefusedPartsCase {
    messages: Vec<String>,
}

#[derive(Deserialize)]
struct Utf8LimitCase {
    text: String,
    limit: usize,
    over_limit: bool,
}

#[derive(Deserialize)]
struct ProtocolWindowVectors {
    view_floor: u16,
    home_major: u16,
    refused_view_majors: Vec<u16>,
    accepted_view_majors: Vec<u16>,
    refused_worker_majors: Vec<u16>,
    accepted_worker_majors: Vec<u16>,
}

#[derive(Deserialize)]
struct PathPrecedenceVectors {
    tailscale_lead_ms: u64,
    private_lead_ms: u64,
    preferred_cases: Vec<PreferredCase>,
    dial_schedules: Vec<DialScheduleCase>,
    standby_list_filtering: StandbyFilteringCase,
}

#[derive(Deserialize)]
struct PreferredCase {
    expected: Vec<String>,
    expected_tailscale: Vec<String>,
}

#[derive(Deserialize)]
struct DialScheduleCase {
    tailscale_enabled: bool,
    expected_attempts: Vec<ScheduledAttempt>,
}

#[derive(Deserialize)]
struct ScheduledAttempt {
    delay_ms: u64,
    over_tailscale: bool,
}

#[derive(Deserialize)]
struct StandbyFilteringCase {
    expected_ids: Vec<String>,
    expected_first_listens: Vec<String>,
}

#[derive(Deserialize)]
struct CursorAndGenerationVectors {
    generation_fencing: GenerationFencingVectors,
    board_deltas: BoardDeltaVectors,
}

#[derive(Deserialize)]
struct GenerationFencingVectors {
    cases: Vec<GenerationCase>,
}

#[derive(Deserialize)]
struct GenerationCase {
    known_home_number: Option<u64>,
    welcome_home_number: Option<u64>,
    accepted: bool,
    second_home: bool,
}

#[derive(Deserialize)]
struct BoardDeltaVectors {
    base_board: Value,
    contiguous_delta: Value,
    stale_delta: Value,
    gap_delta: Value,
    expected_after_contiguous_seq: u64,
    expected_after_stale_seq: u64,
}

fn load_vectors() -> Result<Vectors, Box<dyn Error>> {
    let vectors: Vectors = serde_json::from_str(RUST_FIXTURE)?;
    assert_eq!(vectors.schema, "orbist-reconnect-conformance/1");
    Ok(vectors)
}

fn decode_pin_32(pin: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    assert_eq!(pin.len(), 43);
    let bytes = URL_SAFE_NO_PAD.decode(pin)?;
    assert_eq!(bytes.len(), 32);
    Ok(bytes)
}

#[test]
fn shared_fixture_matches_ios_and_android_copy() {
    assert_eq!(RUST_FIXTURE, IOS_FIXTURE);
}

fn verify_pairing_envelopes(
    p: &Ed25519ProofVector,
    identity: &PeerIdentity,
    proof: IdentityProof,
) -> Result<(), Box<dyn Error>> {
    let home_addr: SocketAddr = p.home_address.parse()?;
    let offer = PairingOffer {
        offer_id: [p.offer_id_byte; 32],
        secret: [p.offer_secret_byte; 32],
        device_name: p.device_name.clone(),
        role: p.role,
        expires_at: Timestamp(p.expires_at),
        home: HomePin {
            identity: identity.clone(),
            address: home_addr,
        },
    };
    let token = offer.to_token()?;
    assert_eq!(PairingOffer::from_str(&token)?, offer);
    assert!(PairingOffer::from_str("not-a-valid-token!!!").is_err());

    let hello = Envelope::new(Message::Hello {
        role: p.role,
        advertisement: Advertisement::new(ProtocolVersion::CURRENT, &["frame-parts"]),
        proof: proof.clone(),
    });
    assert_eq!(Envelope::decode(&hello.encode()?)?, hello);

    let accept = Envelope::new(Message::PairingAccept(PairingAccept {
        offer_id: offer.offer_id,
        secret: offer.secret,
        role: p.role,
        advertisement: Advertisement::new(ProtocolVersion::CURRENT, &["frame-parts"]),
        proof,
    }));
    assert_eq!(Envelope::decode(&accept.encode()?)?, accept);

    for reason in [
        Refusal::InvalidProof,
        Refusal::ForeignTailnet,
        Refusal::Revoked,
        Refusal::NotEnrolled,
        Refusal::CredentialExpired,
        Refusal::CredentialReused,
    ] {
        let refused = Envelope::new(Message::Refused {
            reason,
            detail: None,
        });
        assert_eq!(Envelope::decode(&refused.encode()?)?, refused);
    }
    Ok(())
}

#[test]
fn pinned_identity_proofs_offers_and_refusals() -> Result<(), Box<dyn Error>> {
    let vectors = load_vectors()?;
    let id_vec = &vectors.pinned_identity;
    let expected_pin = decode_pin_32(&id_vec.expected_pin)?;
    assert_eq!(expected_pin.len(), 32);
    assert_eq!(id_vec.wrong_pin.len(), 43);
    assert_ne!(id_vec.expected_pin, id_vec.wrong_pin);

    for link in &id_vec.valid_join_links {
        assert!(link.link.starts_with("orbist://join?"));
        assert_eq!(decode_pin_32(&link.expected_pin)?.len(), 32);
        assert_eq!(decode_pin_32(&link.expected_code)?.len(), 32);
        assert_ne!(link.expected_addresses, [] as [String; 0]);
        assert_eq!(link.expected_addresses.len(), link.expected_routes.len());
    }
    assert_ne!(id_vec.refused_join_links.len(), 0);
    for refused in &id_vec.refused_join_links {
        assert_ne!(refused.link, "");
        assert!(matches!(
            refused.error_kind.as_str(),
            "damaged" | "unsupported"
        ));
    }
    assert_ne!(id_vec.refused_addresses, [] as [String; 0]);

    let p = &id_vec.ed25519_proof;
    let key = DeviceKey::from_secret(&[p.secret_byte; 32]);
    let nonce = [p.nonce_byte; 32];
    let wrong_nonce = [p.wrong_nonce_byte; 32];
    let identity = PeerIdentity {
        node_key: NodeKey(p.node_key.clone()),
        tailnet_id: TailnetId(p.tailnet_id.clone()),
        device_name: p.device_name.clone(),
    };
    let transcript = Transcript {
        nonce: &nonce,
        identity: &identity,
        role: p.role,
    };
    let proof = key.prove(&transcript)?;
    assert!(proof.verifies(&transcript));

    let wrong_nonce_tx = Transcript {
        nonce: &wrong_nonce,
        identity: &identity,
        role: p.role,
    };
    assert!(!proof.verifies(&wrong_nonce_tx));

    let wrong_role_tx = Transcript {
        nonce: &nonce,
        identity: &identity,
        role: p.wrong_role,
    };
    assert!(!proof.verifies(&wrong_role_tx));

    let foreign_identity = PeerIdentity {
        node_key: NodeKey(p.node_key.clone()),
        tailnet_id: TailnetId(p.wrong_tailnet_id.clone()),
        device_name: p.device_name.clone(),
    };
    let foreign_tx = Transcript {
        nonce: &nonce,
        identity: &foreign_identity,
        role: p.role,
    };
    assert!(!proof.verifies(&foreign_tx));

    let mut tampered = proof.clone();
    if let Some(first) = tampered.signature.first_mut() {
        *first ^= 0xff;
    }
    assert!(!tampered.verifies(&transcript));

    let wrong_key_proof = IdentityProof {
        device_key: [0xaa; 32],
        signature: proof.signature.clone(),
    };
    assert!(!wrong_key_proof.verifies(&transcript));

    verify_pairing_envelopes(p, &identity, proof)
}

fn verify_protocol_window(win: &ProtocolWindowVectors) -> Result<(), Box<dyn Error>> {
    assert_eq!(win.view_floor, VIEW_FLOOR);
    assert_eq!(win.home_major, HOME_MAJOR);
    let local = Advertisement::new(ProtocolVersion::CURRENT, &["frame-parts", "work"]);
    for &major in &win.accepted_view_majors {
        let remote = Advertisement::new(ProtocolVersion { major, minor: 0 }, &["frame-parts"]);
        let negotiated = negotiate(&local, &remote, Role::Phone)?;
        assert_eq!(negotiated.version.major, major);
        assert!(negotiated.allows("frame-parts"));
    }
    for &major in &win.refused_view_majors {
        let wire = format!(r#"{{"major":{major},"minor":0,"message":{{"type":"idle"}}}}"#);
        assert_eq!(
            Envelope::decode(wire.as_bytes()),
            Err(ProtocolError::MajorOutOfWindow {
                offered: major,
                floor: VIEW_FLOOR,
                ceiling: HOME_MAJOR,
            })
        );
        assert_eq!(
            authorize(
                ProtocolVersion { major, minor: 0 },
                Reach::Views,
                Effect::Change,
                "inf:task:interrupt",
                &[json!("t-1")]
            ),
            Err(if major < HOME_MAJOR {
                Denial::Peer
            } else {
                Denial::Home
            })
        );
    }
    for &major in &win.accepted_worker_majors {
        let remote = Advertisement::new(ProtocolVersion { major, minor: 0 }, &["work"]);
        assert!(negotiate(&local, &remote, Role::Worker).is_ok());
    }
    for &major in &win.refused_worker_majors {
        let remote = Advertisement::new(ProtocolVersion { major, minor: 0 }, &["work"]);
        assert!(negotiate(&local, &remote, Role::Worker).is_err());
    }
    Ok(())
}

#[test]
fn framing_contract_parts_and_protocol_window() -> Result<(), Box<dyn Error>> {
    let vectors = load_vectors()?;
    let framing = &vectors.framing;
    assert_eq!(framing.max_frame_bytes, 67_108_864);

    for case in &framing.contract_frames.valid {
        let mut with_future: Value = serde_json::from_str(&case.raw)?;
        if let Some(obj) = with_future.as_object_mut() {
            obj.insert("futureField".into(), json!(true));
        }
        let decoded: Frame = serde_json::from_value(with_future)?;
        let expected_value: Value = serde_json::from_str(&case.raw)?;
        assert_eq!(
            serde_json::to_value(&decoded)?,
            expected_value,
            "{}",
            case.name
        );

        if case.kind == "push" {
            if let Some(channel) = &case.channel {
                assert!(known_push(channel), "{}", case.name);
            }
        } else if case.kind == "invoke"
            && let Some(channel) = &case.channel
        {
            let classified = classify(channel);
            assert!(classified.is_some(), "{}", case.name);
        }
    }

    for case in &framing.contract_frames.refused_wire {
        assert!(
            serde_json::from_str::<Frame>(&case.raw).is_err(),
            "{}",
            case.name
        );
    }

    for case in &framing.contract_frames.refused_payload_decode {
        let decoded: Frame = serde_json::from_str(&case.raw)?;
        assert!(matches!(decoded, Frame::Push { ref channel, .. } if channel == &case.channel));
        assert!(known_push(&case.channel));
    }

    for case in &framing.frame_parts.valid {
        let joined: String = case.pieces.iter().map(String::as_str).collect();
        assert_eq!(joined, case.expected);
        assert_eq!(joined.len(), case.expected_utf8_bytes);
        if let Some(header) = &case.header {
            let parsed: Value = serde_json::from_str(header)?;
            assert_eq!(parsed.get("t").and_then(Value::as_str), Some("parts"));
            assert_eq!(
                parsed.get("bytes").and_then(Value::as_u64),
                Some(u64::try_from(case.expected_utf8_bytes)?)
            );
        }
        let frame: Frame = serde_json::from_str(&joined)?;
        assert!(matches!(frame, Frame::Push { ref channel, .. } if known_push(channel)));
    }

    let max_frame_i64 = i64::try_from(framing.max_frame_bytes)?;
    for case in &framing.frame_parts.refused {
        let first = case.messages.first().map_or("", String::as_str);
        let parsed: Value = serde_json::from_str(first)?;
        assert_eq!(parsed.get("t").and_then(Value::as_str), Some("parts"));
        let declared = parsed.get("bytes").and_then(Value::as_i64);
        let invalid_header = declared.is_none_or(|b| b <= 0 || b > max_frame_i64);
        if !invalid_header {
            let body_bytes: usize = case.messages.iter().skip(1).map(String::len).sum();
            assert_ne!(Some(i64::try_from(body_bytes)?), declared);
        }
    }

    for case in &framing.utf8_byte_limits {
        assert_eq!(case.text.len() > case.limit, case.over_limit);
    }

    verify_protocol_window(&framing.protocol_window)
}

#[test]
fn path_precedence_and_standby_welcome_wire() -> Result<(), Box<dyn Error>> {
    let vectors = load_vectors()?;
    let path = &vectors.path_precedence;
    assert_eq!(path.tailscale_lead_ms, 1500);
    assert_eq!(path.private_lead_ms, 500);

    for case in &path.preferred_cases {
        let unique: BTreeSet<&str> = case.expected.iter().map(String::as_str).collect();
        assert_eq!(unique.len(), case.expected.len());
        for ts in &case.expected_tailscale {
            assert!(unique.contains(ts.as_str()));
        }
    }

    for sched in &path.dial_schedules {
        let direct: Vec<&ScheduledAttempt> = sched
            .expected_attempts
            .iter()
            .filter(|a| !a.over_tailscale)
            .collect();
        let ts: Vec<&ScheduledAttempt> = sched
            .expected_attempts
            .iter()
            .filter(|a| a.over_tailscale)
            .collect();
        assert!(direct.iter().any(|a| a.delay_ms == 0));
        assert!(direct.iter().all(|a| a.delay_ms < path.tailscale_lead_ms));
        if sched.tailscale_enabled {
            assert!(!ts.is_empty());
            assert!(ts.iter().all(|a| a.delay_ms == path.tailscale_lead_ms));
        } else {
            assert!(ts.is_empty());
        }
    }

    assert_eq!(path.standby_list_filtering.expected_ids, ["mini"]);
    assert_eq!(
        path.standby_list_filtering.expected_first_listens,
        ["100.101.4.7:47624", "192.168.1.30:47624"]
    );

    let standby_addr: SocketAddr = path.standby_list_filtering.expected_first_listens[0].parse()?;
    let welcome = Envelope::new(Message::Welcome {
        advertisement: Advertisement::new(ProtocolVersion::CURRENT, &["frame-parts"]),
        role: Role::Phone,
        generation: 2,
        standbys: vec![HomePin {
            identity: PeerIdentity {
                node_key: NodeKey("nodekey:mini".into()),
                tailnet_id: TailnetId("tailnet-orbist-test".into()),
                device_name: "Mac mini".into(),
            },
            address: standby_addr,
        }],
    });
    let wire = welcome.encode()?;
    assert_eq!(Envelope::decode(&wire)?, welcome);

    Ok(())
}

#[test]
fn cursor_generation_fencing_and_board_delta_frames() -> Result<(), Box<dyn Error>> {
    let vectors = load_vectors()?;
    let cg = &vectors.cursor_and_generation;

    for case in &cg.generation_fencing.cases {
        let known = case.known_home_number.unwrap_or(1);
        let offered = case.welcome_home_number.unwrap_or(1);
        if offered < known {
            assert!(!case.accepted);
        }
        if case.second_home {
            assert!(!case.accepted);
        }
    }

    let stale = Envelope::new(Message::Refused {
        reason: Refusal::StaleGeneration,
        detail: None,
    });
    assert_eq!(Envelope::decode(&stale.encode()?)?, stale);

    let not_leader = Envelope::new(Message::NotLeader {
        leader: "Mac mini".into(),
    });
    assert_eq!(Envelope::decode(&not_leader.encode()?)?, not_leader);

    let bd = &cg.board_deltas;
    let base_push = Frame::Push {
        seq: 1,
        channel: "inf:tasks".into(),
        payload: bd.base_board.clone(),
    };
    let base_wire = serde_json::to_string(&base_push)?;
    assert_eq!(serde_json::from_str::<Frame>(&base_wire)?, base_push);
    assert!(known_push("inf:tasks"));
    assert!(known_push("inf:tasks:delta"));

    let base_seq = bd.base_board.get("seq").and_then(Value::as_u64);
    let cont_base = bd.contiguous_delta.get("baseSeq").and_then(Value::as_u64);
    let cont_seq = bd.contiguous_delta.get("seq").and_then(Value::as_u64);
    assert_eq!(cont_base, base_seq);
    assert_eq!(cont_seq, Some(bd.expected_after_contiguous_seq));

    let stale_seq = bd.stale_delta.get("seq").and_then(Value::as_u64);
    assert!(stale_seq <= base_seq);
    assert_eq!(base_seq, Some(bd.expected_after_stale_seq));

    let gap_base = bd.gap_delta.get("baseSeq").and_then(Value::as_u64);
    assert_ne!(gap_base, base_seq);

    for (seq, delta) in [
        (2, &bd.contiguous_delta),
        (3, &bd.stale_delta),
        (4, &bd.gap_delta),
    ] {
        let push = Frame::Push {
            seq,
            channel: "inf:tasks:delta".into(),
            payload: delta.clone(),
        };
        let wire = serde_json::to_string(&push)?;
        assert_eq!(serde_json::from_str::<Frame>(&wire)?, push);
    }

    Ok(())
}
