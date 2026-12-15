use std::{io, path::Path, process::Command};

fn installer_matrix(case: &str) -> io::Result<()> {
    let status = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args(["-B", "scripts/install_test.py", case])
        .status()?;
    assert!(status.success(), "{case} failed with {status}");
    Ok(())
}

#[test]
fn clean_host_install() -> io::Result<()> {
    installer_matrix("CleanHost")
}

#[test]
fn resolve_manifest() -> io::Result<()> {
    installer_matrix("Resolution")
}

#[test]
fn preserve_working_copy() -> io::Result<()> {
    installer_matrix("Replacement")
}
