use super::*;

fn files(value: &str) -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("config.toml".into(), value.as_bytes().to_vec()),
        ("skills/review/SKILL.md".into(), b"review".to_vec()),
    ])
}

#[test]
fn preview_is_read_only_and_repair_preserves_rollback() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("state");
    let root = store.join("accounts/a");
    let call = |op, rev| reconcile(op, &store, &root, rev, &files(rev));
    let config = root.join("config.toml");
    assert_eq!(
        call("diff", "first").unwrap()["changes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(!store.exists());
    call("apply", "first").unwrap();
    call("apply", "next").unwrap();
    assert_eq!(call("apply", "next").unwrap()["changes"], json!([]));
    fs::remove_file(&config).unwrap();
    assert_eq!(call("doctor", "next").unwrap()["drift"], true);
    call("repair", "next").unwrap();
    assert_eq!(fs::read(&config).unwrap(), b"next");
    call("rollback", "ignored").unwrap();
    assert_eq!(fs::read(config).unwrap(), b"first");
}

#[test]
fn edits_block_the_entire_deployment_including_file_removal() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("state");
    let root = tmp.path().join("standalone");
    fs::create_dir(&root).unwrap();
    let config = root.join("config.toml");
    fs::write(&config, b"user").unwrap();
    assert!(reconcile("apply", &store, &root, "one", &files("one")).is_err());
    fs::remove_file(&config).unwrap();
    reconcile("apply", &store, &root, "one", &files("one")).unwrap();
    fs::write(root.join("notes"), b"private").unwrap();
    fs::write(
        root.join("skills/review/SKILL.md").with_file_name("other"),
        b"other",
    )
    .unwrap();
    fs::write(&config, b"edited").unwrap();
    let next = BTreeMap::from([("a.txt".into(), b"first".to_vec())]);
    for op in ["apply", "repair"] {
        assert!(reconcile(op, &store, &root, "two", &next).is_err());
        assert!(!root.join("a.txt").exists());
    }
    assert_eq!(fs::read(&config).unwrap(), b"edited");
    fs::write(&config, b"one").unwrap();
    reconcile("apply", &store, &root, "two", &next).unwrap();
    assert!(!config.exists());
    assert_eq!(fs::read(root.join("notes")).unwrap(), b"private");
    assert_eq!(
        fs::read(root.join("skills/review/other")).unwrap(),
        b"other"
    );
}

#[test]
fn credential_and_ambiguous_paths_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    for name in [
        "auth.json",
        "../other",
        "dir//file",
        "foo\\win",
        "/root",
        ".credentials.json",
        "a/.git/config",
        "a/./b",
        "secret.env",
        "C:outside",
        "tokens.json",
        "NUL.txt",
        "a/COM1",
        ".env.private",
        "credentials.db",
        "oauth_creds.json",
    ] {
        let data = BTreeMap::from([(name.into(), vec![])]);
        assert!(
            reconcile("apply", tmp.path(), &tmp.path().join("a"), "rev", &data).is_err(),
            "{name}"
        );
    }
}

#[cfg(unix)]
#[test]
fn independent_accounts_only_link_immutable_skills_and_detect_tampering() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("state");
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    for root in [&a, &b] {
        reconcile("apply", &store, root, "one", &files("one")).unwrap();
        assert!(!root.join("config.toml").is_symlink());
    }
    let skill = "skills/review/SKILL.md";
    let object = fs::read_link(a.join(skill)).unwrap();
    assert_eq!(object, fs::read_link(b.join(skill)).unwrap());
    assert!(object.starts_with(store.canonicalize().unwrap()));
    fs::write(a.join("config.toml"), b"mine").unwrap();
    assert_eq!(fs::read(b.join("config.toml")).unwrap(), b"one");
    fs::remove_file(&object).unwrap();
    fs::write(&object, b"tampered").unwrap();
    assert!(reconcile("apply", &store, &b, "two", &files("two")).is_err());
    assert_eq!(fs::read(b.join("config.toml")).unwrap(), b"one");
}

#[cfg(unix)]
#[test]
fn symlinked_ancestors_and_redirected_targets_cannot_escape() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("state");
    let root = tmp.path().join("a");
    fs::create_dir(&root).unwrap();
    symlink(tmp.path(), root.join("skills")).unwrap();
    assert!(reconcile("apply", &store, &root, "rev", &files("one")).is_err());
    assert!(!root.join("config.toml").exists());
    assert!(!tmp.path().join("review").exists());
    fs::remove_file(root.join("skills")).unwrap();
    symlink(tmp.path().join("secret"), root.join("config.toml")).unwrap();
    assert!(reconcile("apply", &store, &root, "rev", &files("one")).is_err());
    assert!(!tmp.path().join("secret").exists());
}

#[test]
fn a_corrupt_previous_snapshot_never_replaces_the_current_one() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("state");
    let root = tmp.path().join("home");
    for rev in ["old", "new"] {
        reconcile("apply", &store, &root, rev, &files(rev)).unwrap();
    }
    let object = store.join("deploy/objects").join(digest(b"old"));
    #[cfg(windows)]
    {
        let mut permissions = object.metadata().unwrap().permissions();
        permissions.set_readonly(false);
        fs::set_permissions(&object, permissions).unwrap();
    }
    fs::remove_file(&object).unwrap();
    fs::write(&object, b"unapproved").unwrap();
    assert!(reconcile("rollback", &store, &root, "", &BTreeMap::new()).is_err());
    assert_eq!(fs::read(root.join("config.toml")).unwrap(), b"new");
}

#[test]
fn interrupted_revision_can_return_to_last_applied_without_checkout() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("state");
    let home = tmp.path().join("account");
    reconcile("apply", &store, &home, "one", &files("one")).unwrap();
    let state = store.join("deploy");
    let receipt = state.join(format!(
        "{}.json",
        digest(
            directory(&home, false)
                .unwrap()
                .as_os_str()
                .as_encoded_bytes()
        )
    ));
    let mut history = History::read(&receipt).unwrap();
    let next = Snapshot {
        revision: "interrupted".into(),
        files: BTreeMap::from([("config.toml".to_string(), digest(b"two"))]),
    };
    fs::write(home.join("config.toml"), b"two").unwrap();
    history.pending = Some(next);
    history.save(&receipt).unwrap();
    assert_eq!(
        reconcile("doctor", &store, &home, "one", &files("one")).unwrap()["status"],
        "interrupted"
    );
    reconcile("rollback", &store, &home, "", &BTreeMap::new()).unwrap();
    assert_eq!(fs::read(home.join("config.toml")).unwrap(), b"one");
    assert_eq!(
        reconcile("doctor", &store, &home, "one", &files("one")).unwrap()["status"],
        "applied"
    );
}

#[test]
fn a_reverted_revision_stays_reverted_until_explicit_apply_or_a_new_revision() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("state");
    let root = tmp.path().join("home");
    let call = |op, rev| reconcile(op, &store, &root, rev, &files(rev)).unwrap();
    call("apply", "good");
    call("auto", "bad");
    call("rollback", "");
    assert_eq!(call("auto", "bad")["applied_revision"], "good");
    assert_eq!(call("auto", "fixed")["applied_revision"], "fixed");
}

#[test]
fn sync_refuses_downgrades_and_equivocation_before_provisioning() {
    use crate::setup::inherited::{approve, receive, shared};
    let home = tempfile::tempdir().unwrap();
    let peer = tempfile::tempdir().unwrap();
    let publish = |value: &str| {
        let files = BTreeMap::from([(
            ".orbist/config.toml".to_owned(),
            format!("version=1\n[defaults.settings]\nmodel='{value}'").into_bytes(),
        )]);
        approve(home.path(), value, &files, &["peer".into()]).unwrap();
        shared(home.path(), "peer").unwrap()
    };
    let old = publish("first");
    let new = publish("next");
    assert!(new.sequence > old.sequence);
    assert_eq!(publish("next"), new);
    let apply = |path: &Path, _: Vec<String>| {
        fs::read_to_string(path.join(".orbist/config.toml")).map_err(|e| e.to_string())
    };
    assert!(
        receive(peer.path(), "home", new.clone(), apply)
            .unwrap()
            .contains("next")
    );
    let called = std::cell::Cell::new(false);
    let denied = |_: &Path, _: Vec<String>| {
        called.set(true);
        Ok(())
    };
    assert!(receive(peer.path(), "home", old.clone(), denied).is_err());
    let mut forged = old.clone();
    forged.sequence = new.sequence;
    assert!(receive(peer.path(), "home", forged, denied).is_err());
    assert!(!called.get());
    assert!(receive(peer.path(), "home", new, apply).is_ok());
    assert!(receive(peer.path(), "other", old, apply).is_ok());
}
