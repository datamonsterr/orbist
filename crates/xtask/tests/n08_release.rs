use std::{env, path::Path, process::Command};

fn python(tests: &[&str]) {
    let result = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args(["-B", "-m", "unittest"])
        .args(tests)
        .status();
    assert!(result.is_ok_and(|status| status.success()));
}

#[test]
fn validate_schema() {
    python(&[
        "scripts.release_notes_test.ReleaseNotesTest.test_validate_schema",
        "scripts.release_notes_test.ReleaseNotesTest.test_cross_file_duplicate_and_exclusions",
    ]);
}

#[test]
fn pinned_audiences() {
    python(&[
        "scripts.release_notes_test.ReleaseNotesTest.test_release_validation",
        "scripts.release_notes_test.ReleaseNotesTest.test_pinned_audiences",
    ]);
}

#[test]
fn manifest() {
    python(&["scripts.release_notes_test.ReleaseNotesTest.test_manifest"]);
}

#[test]
fn store_limits() {
    python(&["scripts.release_notes_test.ReleaseNotesTest.test_store_limits"]);
}

#[test]
fn release_rehearsal() {
    python(&["scripts.release_test.ReleaseTest.test_identity"]);
    if env::var("ORBIST_RELEASE").as_deref() == Ok("1") {
        python(&["scripts.release_test.ReleaseTest.test_distribution"]);
    }
}

#[test]
fn signed_matrix() {
    python(&[
        "scripts.package_test.PackageTest.test_digests_cover_every_target_and_feed_the_manifest",
    ]);
    if env::var("ORBIST_RELEASE").as_deref() == Ok("1") {
        python(&["scripts.release_test.ReleaseTest.test_archives"]);
    }
}
