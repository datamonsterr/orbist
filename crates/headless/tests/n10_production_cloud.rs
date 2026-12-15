#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use orbist_protocol::{
    LocalReply, LocalRequest,
    cloud::{Change, CloudView, Destination, Id, RestoreRequest, SignInChoice},
};
use std::{fs, os::unix::fs::PermissionsExt};
use support::{Client, agent, coordinator, scratch};

fn status(client: &mut Client) -> CloudView {
    match client.call(&LocalRequest::CloudStatus(Id::default())) {
        LocalReply::Cloud(view) => *view,
        other => panic!("{other:?}"),
    }
}

fn retry(client: &mut Client, key: &str) -> orbist_protocol::cloud::SyncState {
    let view = status(client);
    let request = LocalRequest::RetrySync(Change::new(&view, Destination::default()));
    match client.call(&request.keyed(key.into())) {
        LocalReply::Sync(state) => state,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_stock_service_builds_its_own_cloud_state_and_survives_a_restart() {
    let dir = scratch("n10-production");
    let bin = agent(&dir, "exit 0\n");
    let state = dir.join("home");
    let (home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);

    let first = status(&mut client);
    assert_eq!(first.destinations, [Destination::default()]);
    assert_eq!(first.proof, None);
    let base = state.join("personal-cloud");
    assert_eq!(fs::metadata(&base).unwrap().permissions().mode() & 0o077, 0);
    for name in ["custody.vault", "device.key", "authority.json"] {
        let mode = fs::metadata(base.join(name)).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{name}");
    }

    let skip = LocalRequest::SignIn(Change::new(&first, SignInChoice::Skip));
    assert!(matches!(
        client.call(&skip.keyed("skip".into())),
        LocalReply::Identity(_)
    ));
    let synced = retry(&mut client, "sync-1");
    assert!(matches!(synced.last, Some((1, _))));
    assert_eq!((synced.pending, synced.stalled), (0, None));

    let view = status(&mut client);
    let proof = view.proof.expect("restore unlocks after a confirmed copy");
    let preview = client.call(&LocalRequest::PreviewRestore(Change::new(
        &view,
        RestoreRequest {
            copy: Id::new(1).unwrap(),
            proof,
        },
    )));
    let LocalReply::RecoveryPreview(preview) = preview else {
        panic!("{preview:?}")
    };
    let confirm = LocalRequest::ConfirmRestore(Change::new(&view, preview.id));
    assert_eq!(
        client.call(&confirm.keyed("restore-1".into())),
        LocalReply::Restored(1)
    );
    assert!(base.join("restored-workspace").exists());

    let mut future = Change::new(&view, SignInChoice::Skip);
    future.version += 1;
    assert_eq!(
        client.call(&LocalRequest::SignIn(future).keyed("future".into())),
        LocalReply::Refused {
            reason: "Update Orbist before changing cloud settings".into()
        }
    );
    drop((client, home));

    let (home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    let reopened = status(&mut client);
    assert!(matches!(reopened.sync.last, Some((1, _))));
    assert!(reopened.proof.is_some());
    assert!(reopened.identity.skipped);
    let second = retry(&mut client, "sync-2");
    assert!(matches!(second.last, Some((2, _))));
    drop((client, home));
}
