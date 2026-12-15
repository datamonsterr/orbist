#![allow(clippy::unwrap_used)]

mod support;

use std::{fs, sync::atomic::Ordering};

use orbist_domain::projects::ProjectId;
use orbist_engine::work::{
    MemoryError, Published, Reach, SpecError, approve_preference, note_correction, preferences,
    publish_spec, replace_spec, spec_digest, suggestions, undo_preference,
};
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

#[test]
fn a_write_after_the_last_check_is_never_overwritten() {
    let path = scratch("spec-race");
    let spec = path.join("spec.md");
    let base = spec_digest("old\n");
    fs::write(&spec, "human\n").unwrap();

    assert!(matches!(
        replace_spec(&spec, &base, "new\n"),
        Err(SpecError::Conflict)
    ));
    assert_eq!(fs::read_to_string(&spec).unwrap(), "human\n");
    assert!(matches!(
        replace_spec(&spec, &spec_digest(""), "new\n"),
        Err(SpecError::Conflict)
    ));
    assert_eq!(fs::read_to_string(&spec).unwrap(), "human\n");
    assert_eq!(fs::read_dir(&path).unwrap().count(), 1);

    replace_spec(&spec, &spec_digest("human\n"), "merged\n").unwrap();
    assert_eq!(fs::read_to_string(&spec).unwrap(), "merged\n");
    assert_eq!(fs::read_dir(&path).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn a_new_spec_gets_ordinary_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let path = scratch("spec-new");
    let (spec, plain) = (path.join("spec.md"), path.join("plain.md"));
    replace_spec(&spec, &spec_digest(""), "new\n").unwrap();
    fs::write(&plain, "new\n").unwrap();
    let mode = |file| fs::metadata(file).unwrap().permissions().mode();
    assert_eq!(mode(&spec), mode(&plain));
}

fn preference_project() -> ProjectId {
    ProjectId(1)
}

#[test]
fn authorize_lasting_preference() {
    for fault in [DIE_BEFORE_COMMIT, DIE_BEFORE_ACKNOWLEDGMENT] {
        let path = scratch(&format!("preference-{fault}"));
        let project = preference_project();
        let (mut home, _) = boot(&path);
        assert!(!orbist_engine::work::preference_learning(&home).unwrap());
        orbist_engine::work::set_preference_learning(&mut home, true).unwrap();
        note_correction(&mut home, project, "shorter", "a").unwrap();
        note_correction(&mut home, project, "shorter", "b").unwrap();
        drop(home);

        let (mut home, failing) = boot(&path);
        assert_eq!(suggestions(&home, project).unwrap().len(), 1);
        assert_eq!(preferences(&home, project).unwrap(), Vec::<String>::new());
        failing.store(fault, Ordering::SeqCst);
        let reach = Reach::Project(project);
        assert!(approve_preference(&mut home, "r1", reach, "shorter").is_err());
        drop(home);

        let (mut home, _) = boot(&path);
        let survived = fault == DIE_BEFORE_ACKNOWLEDGMENT;
        assert_eq!(!preferences(&home, project).unwrap().is_empty(), survived);
        approve_preference(&mut home, "r1", reach, "shorter").unwrap();
        assert_eq!(preferences(&home, project).unwrap(), ["shorter"]);
        assert_eq!(suggestions(&home, project).unwrap(), []);
        assert_eq!(
            preferences(&home, ProjectId(2)).unwrap(),
            Vec::<String>::new()
        );
    }
}

#[test]
fn restore_prior_preference() {
    let path = scratch("preference-undo");
    let project = preference_project();
    let (mut home, _) = boot(&path);
    approve_preference(&mut home, "r0", Reach::Personal, "plain").unwrap();
    approve_preference(&mut home, "r1", Reach::Project(project), "shorter").unwrap();
    drop(home);

    let (mut home, _) = boot(&path);
    undo_preference(&mut home, "r1").unwrap();
    approve_preference(&mut home, "r1", Reach::Project(project), "shorter").unwrap();
    assert_eq!(preferences(&home, project).unwrap(), ["plain"]);
    assert!(matches!(
        undo_preference(&mut home, "absent"),
        Err(MemoryError::Unknown)
    ));
    drop(home);

    let (home, _) = boot(&path);
    assert_eq!(preferences(&home, project).unwrap(), ["plain"]);
}
