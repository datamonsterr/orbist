#![cfg(unix)]

use orbist_engine::execution::{Harness, Process, Programs, Wire, native_launch};
use serde_json::json;
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    time::{Duration, Instant},
};

fn spawn(root: &tempfile::TempDir, script: &str) -> io::Result<Process> {
    let dir = root.path();
    let path = dir.join("claude");
    fs::write(&path, format!("#!/bin/sh\n{script}\n"))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    let launch = native_launch(Harness::Claude, dir).ok_or(io::ErrorKind::NotFound)?;
    Process::spawn(
        &launch,
        &Programs::confined(dir, dir),
        dir,
        "native-runtime",
        std::sync::Arc::default(),
    )
}

#[test]
fn rejects_invalid_and_truncated_frames_before_later_success() -> io::Result<()> {
    for script in [
        r"echo 'SECRET'; echo '{}'",
        r#"printf '{"data":"SECRET"}'"#,
        r"printf '\377\n'",
        r"echo '[]'",
        r"echo ''",
        r#"printf '{"data":"'; /usr/bin/head -c 4194304 /dev/zero | /usr/bin/tr '\000' x; echo '"}'"#,
    ] {
        let root = tempfile::tempdir()?;
        let mut process = spawn(&root, script)?;
        let Err(error) = process.receive() else {
            unreachable!()
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(!format!("{error:?} {error}").contains("SECRET"));
    }
    Ok(())
}

#[test]
fn handles_crlf_and_backpressure_then_reaps_the_leader() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let mut process = spawn(
        &root,
        r#"read -r line
printf '{"pid":%s}\r\n' "$$"
while :; do echo '{}'; done"#,
    )?;
    process.send(&json!({"input":"hello"}))?;
    let pid = process
        .receive()?
        .and_then(|m| m["pid"].as_i64())
        .and_then(|n| i32::try_from(n).ok())
        .and_then(rustix::process::Pid::from_raw)
        .ok_or(io::ErrorKind::InvalidData)?;
    for _ in 0..32 {
        assert_eq!(process.receive()?, Some(json!({})));
    }
    drop(process);
    assert_eq!(
        rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::NOHANG).err(),
        Some(rustix::io::Errno::CHILD)
    );
    Ok(())
}

#[test]
fn leader_exit_with_inherited_stdout_ends_prompt_and_kills_descendant() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let mut process = spawn(
        &root,
        r"(/bin/sleep 2; echo alive >survivor) &
echo '{}'",
    )?;
    assert_eq!(process.receive()?, Some(json!({})));
    let start = Instant::now();
    assert!(process.receive()?.is_none());
    drop(process);
    assert!(start.elapsed() < Duration::from_secs(2));
    std::thread::sleep(Duration::from_millis(2200));
    assert!(!root.path().join("survivor").exists());
    Ok(())
}
