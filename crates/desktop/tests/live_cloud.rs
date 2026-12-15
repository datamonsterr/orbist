#![allow(clippy::expect_used)]
#![cfg(unix)]

mod common;

use common::served::Served;
use orbist_desktop::sources::DeviceSource;
use orbist_engine::execution::Programs;
use orbist_protocol::cloud::{Change, SignInChoice};
use orbist_protocol::{LocalReply, LocalRequest};

#[test]
fn skip_is_durable_and_stale_choices_leave_the_live_view_unchanged() {
    let folder = tempfile::tempdir().expect("desktop profile");
    let home = Served::new(folder.path(), Programs::none());
    let initial = home.cloud().expect("local service supports cloud status");
    assert!(!initial.identity.skipped);
    let skip = LocalRequest::SignIn(Change::new(&initial, SignInChoice::Skip));
    assert!(matches!(
        home.cloud_request(skip),
        Ok(LocalReply::Identity(identity)) if identity.skipped
    ));
    let current = home.cloud().expect("updated service view");
    assert!(current.identity.skipped);
    assert_eq!(current.routes, initial.routes);
    assert!(current.identity.issuer.is_none());
    let stale = LocalRequest::SignIn(Change::new(&initial, SignInChoice::Google));
    assert!(home.cloud_request(stale).is_err());
    assert_eq!(home.cloud(), Some(current.clone()));
    drop(home);
    let reopened = Served::new(folder.path(), Programs::none());
    assert_eq!(
        reopened.cloud().expect("saved identity").identity,
        current.identity
    );
}
