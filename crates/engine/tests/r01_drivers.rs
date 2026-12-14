#![cfg(unix)]
use std::{fs, os::unix::fs::PermissionsExt};

use orbist_engine::execution::{Harness, discover, native_offer};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};

#[test]
fn discover_installed_native_drivers() -> Result<(), Box<dyn std::error::Error>> {
    let bin = tempfile::tempdir()?;
    for (name, script) in [
        ("codex", "#!/bin/sh\necho codex-cli 1.2.3\n"),
        ("agy", "#!/bin/sh\nexit 1\n"),
    ] {
        let path = bin.path().join(name);
        fs::write(&path, script)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
    }
    let found = discover(bin.path().as_os_str());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].harness, Harness::Codex);
    assert_eq!(found[0].version, "codex-cli 1.2.3");
    let peer = PeerIdentity {
        node_key: NodeKey("node-worker".to_owned()),
        tailnet_id: TailnetId("tailnet".to_owned()),
        device_name: "worker".to_owned(),
    };
    assert!(native_offer(&found, Harness::Codex, &peer).is_some());
    assert!(native_offer(&found, Harness::Claude, &peer).is_none());
    Ok(())
}
