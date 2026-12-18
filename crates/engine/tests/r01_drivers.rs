#![cfg(unix)]
use std::{fs, os::unix::fs::PermissionsExt};

use orbist_engine::execution::{Harness, Programs, discover, native_offer};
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
    let found = discover(&Programs::confined(bin.path(), bin.path()));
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

fn installed_claude(folder: &std::path::Path) -> std::io::Result<()> {
    let path = folder.join("claude");
    fs::write(&path, "#!/bin/sh\necho 9.9\n")?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
}

#[test]
#[should_panic(expected = "outside the test folder")]
fn a_test_cannot_launch_a_claude_installed_on_its_path() {
    let machine = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
    let own = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
    installed_claude(machine.path()).unwrap_or_else(|error| panic!("{error}"));
    drop(discover(&Programs::confined(machine.path(), own.path())));
}

#[test]
#[should_panic(expected = "outside the test folder")]
fn a_link_out_of_the_test_folder_is_refused() {
    let machine = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
    let own = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
    installed_claude(machine.path()).unwrap_or_else(|error| panic!("{error}"));
    std::os::unix::fs::symlink(machine.path().join("claude"), own.path().join("claude"))
        .unwrap_or_else(|error| panic!("{error}"));
    drop(Programs::confined(own.path(), own.path()).resolve("claude"));
}

#[test]
fn a_test_binary_gets_no_installed_programs() {
    assert_eq!(Programs::installed().resolve("sh"), None);
}

#[test]
fn pi_prefers_stdout_versions_and_falls_back_to_stderr() -> std::io::Result<()> {
    for (body, expected) in [
        ("echo 0.73.1", Some("0.73.1")),
        ("echo 0.73.1 >&2", Some("0.73.1")),
        ("echo warning; echo 0.73.1", Some("0.73.1")),
        ("echo warning; echo 0.73.1 >&2", Some("0.73.1")),
        ("echo 1.2.3 >&2; echo 0.73.1", Some("0.73.1")),
        ("echo 0.73.1; exit 1", None),
    ] {
        let bin = tempfile::tempdir()?;
        let path = bin.path().join("pi");
        fs::write(&path, format!("#!/bin/sh\n{body}\n"))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        let found = discover(&Programs::confined(bin.path(), bin.path()));
        assert_eq!(
            found.first().map(|d| d.version.as_str()),
            expected,
            "{body}"
        );
    }
    Ok(())
}
