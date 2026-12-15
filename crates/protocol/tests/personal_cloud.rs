use orbist_protocol::{LocalReply, LocalRequest, cloud::*};

#[test]
fn keyed_changes_and_scoped_reads() {
    let wire = r#"{"type":"keyed","body":{"key":"launch","request":{"type":"sign_in","body":{"version":1,"workspace":1,"expected":2,"value":"skip"}}}}"#;
    let request = LocalRequest::SignIn(Change {
        version: 1,
        workspace: Id::default(),
        expected: 2,
        value: SignInChoice::Skip,
    })
    .keyed("launch".into());
    assert_eq!(serde_json::to_string(&request).unwrap(), wire);
    assert_eq!(serde_json::from_str::<LocalRequest>(wire).unwrap(), request);
    assert_eq!(
        serde_json::from_str::<LocalRequest>(r#"{"type":"cloud_status","body":1}"#).unwrap(),
        LocalRequest::CloudStatus(Id::default())
    );
    assert!(serde_json::from_str::<LocalRequest>(r#"{"type":"cloud_status","body":0}"#).is_err());
    assert!(
        serde_json::from_str::<LocalRequest>(
            &wire.replace("\"expected\"", "\"role\":\"owner\",\"expected\"")
        )
        .is_err()
    );
    assert_eq!(
        serde_json::from_str::<LocalReply>(r#"{"type":"pending","body":1}"#).unwrap(),
        LocalReply::Pending(Id::default())
    );
}
