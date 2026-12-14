#![allow(clippy::unwrap_used)]

mod support;

use std::{fs, sync::atomic::Ordering};

use orbist_engine::work::{Published, SpecError, publish_spec, spec_digest};
use support::{DIE_BEFORE_ACKNOWLEDGMENT, DIE_BEFORE_COMMIT, boot, scratch};

#[test]
fn protect_spec_edits() {
    for fault in [DIE_BEFORE_COMMIT, DIE_BEFORE_ACKNOWLEDGMENT] {
        let path = scratch(&format!("spec-{fault}"));
        let spec = path.join("spec.md");
        fs::write(&spec, "old\n").unwrap();
        let base = spec_digest("old\n");
        let (mut home, failing) = boot(&path);
        failing.store(fault, Ordering::SeqCst);
        assert!(publish_spec(&mut home, "u1", &spec, &base, "new\n").is_err());
        assert_eq!(fs::read_to_string(&spec).unwrap(), "new\n");
        drop(home);

        let (mut home, _) = boot(&path);
        assert_eq!(
            publish_spec(&mut home, "u1", &spec, &base, "new\n").unwrap(),
            Published::Already
        );
        fs::write(&spec, "human\n").unwrap();
        assert_eq!(
            publish_spec(&mut home, "u1", &spec, &base, "new\n").unwrap(),
            Published::Already
        );
        assert!(matches!(
            publish_spec(&mut home, "u2", &spec, &base, "newer\n"),
            Err(SpecError::Conflict)
        ));
        assert_eq!(fs::read_to_string(&spec).unwrap(), "human\n");
    }
}

#[cfg(unix)]
#[test]
fn protect_spec_edits_when_the_disk_refuses_the_write() {
    use std::os::unix::fs::PermissionsExt;

    let path = scratch("spec-full");
    let folder = path.join("docs");
    fs::create_dir_all(&folder).unwrap();
    let spec = folder.join("spec.md");
    fs::write(&spec, "old\n").unwrap();
    fs::set_permissions(&spec, fs::Permissions::from_mode(0o640)).unwrap();
    let (mut home, _) = boot(&path);
    let base = spec_digest("old\n");

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
    let refused = publish_spec(&mut home, "u1", &spec, &base, "new\n");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();

    assert!(matches!(refused, Err(SpecError::Io(_))));
    assert_eq!(fs::read_to_string(&spec).unwrap(), "old\n");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    assert_eq!(
        publish_spec(&mut home, "u1", &spec, &base, "new\n").unwrap(),
        Published::Written
    );
    let mode = fs::metadata(&spec).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
}
