#![allow(clippy::unwrap_used, clippy::panic)]

use orbist_protocol::{
    Advertisement, Envelope, HOME_MAJOR, Message, ProtocolError, ProtocolVersion, Role, VIEW_FLOOR,
    negotiate,
};

fn advertisement(major: u16, capabilities: &[&str]) -> Advertisement {
    Advertisement::new(ProtocolVersion { major, minor: 0 }, capabilities)
}

#[test]
fn unknown_response_fields_are_tolerated() {
    let wire = br#"{"major":16,"minor":9,"later":true,"message":{"type":"welcome","body":{"advertisement":{"version":{"major":16,"minor":9},"capabilities":["new-thing"],"extra":1},"role":"worker","generation":1,"standbys":[],"extra":[]}}}"#;
    let envelope = Envelope::decode(wire).unwrap();
    assert!(matches!(envelope.message, Message::Welcome { .. }));
}

#[test]
fn majors_outside_the_window_are_refused_before_the_body_is_read() {
    for major in [VIEW_FLOOR - 1, HOME_MAJOR + 1] {
        let wire = format!(r#"{{"major":{major},"minor":0,"message":{{"type":"foreign"}}}}"#);
        assert_eq!(
            Envelope::decode(wire.as_bytes()).unwrap_err(),
            ProtocolError::MajorOutOfWindow {
                offered: major,
                floor: VIEW_FLOOR,
                ceiling: HOME_MAJOR
            }
        );
    }
}

#[test]
fn workers_require_the_home_major_and_views_accept_the_floor() {
    let home = advertisement(HOME_MAJOR, &["progress", "work"]);
    let older = advertisement(VIEW_FLOOR, &["work"]);
    assert!(matches!(
        negotiate(&home, &older, Role::Worker),
        Err(ProtocolError::MajorOutOfWindow {
            floor: HOME_MAJOR,
            ..
        })
    ));
    let view = negotiate(&home, &older, Role::Phone).unwrap();
    assert_eq!(view.version.major, VIEW_FLOOR);
    assert!(view.allows("work"));
    assert!(!view.allows("progress"));
}

#[test]
fn encoded_messages_round_trip() {
    let message = Message::Idle;
    let wire = Envelope::new(message.clone()).encode().unwrap();
    assert_eq!(Envelope::decode(&wire).unwrap().message, message);
}

#[test]
fn system1_local_wire() {
    use orbist_protocol::LocalRequest;
    use orbist_system1::Scope;
    let wire = r#"{"type":"read_system1","body":{"scope":{"computer":{"machine":"home"}}}}"#;
    let read = LocalRequest::ReadSystem1 {
        scope: Scope::Computer {
            machine: "home".into(),
        },
    };
    assert_eq!(serde_json::to_string(&read).unwrap(), wire);
    assert_eq!(serde_json::from_str::<LocalRequest>(wire).unwrap(), read);
}

#[test]
fn refresh_quota_local_wire() {
    use orbist_protocol::LocalRequest;
    let wire = r#"{"type":"refresh_quota"}"#;
    let refresh = LocalRequest::RefreshQuota;
    assert_eq!(serde_json::to_string(&refresh).unwrap(), wire);
    assert_eq!(serde_json::from_str::<LocalRequest>(wire).unwrap(), refresh);
}
