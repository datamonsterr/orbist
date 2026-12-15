#![cfg(unix)]

use anyhow::{Context, Result};
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};

#[test]
fn private_invitation_and_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let state = dir.path().join("state");
    let link = dir.path().join("join");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_orbist-mobile"));
    cmd.args(["--bind", "127.0.0.1:0", "--state"])
        .arg(state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut first = cmd.arg("--link-file").arg(&link).spawn()?;
    first
        .stdin
        .take()
        .context("stdin")?
        .write_all(b"note Review\nquit\n")?;
    let output = first.wait_with_output()?;
    assert!(output.status.success());
    let url = fs::read_to_string(&link)?;
    assert_eq!(fs::metadata(&link)?.permissions().mode() & 0o777, 0o600);
    let stdout = String::from_utf8(output.stdout)?;
    let addr = stdout
        .lines()
        .next()
        .context("no output")?
        .strip_prefix("listening ")
        .context("address")?;
    assert!(url.starts_with(&format!("orbist://join?as=view&at={addr}&key=")));
    let (_, code) = url.split_once("&code=").context("code")?;
    assert_eq!(code.len(), 43);
    assert!(!stdout.contains(code) && output.stderr.is_empty());
    assert!(!cmd.output()?.status.success());
    let unchanged = fs::read_to_string(&link)? == url;
    assert!(unchanged);
    fs::remove_file(link)?;
    let mut second = cmd.spawn()?;
    second
        .stdin
        .take()
        .context("stdin")?
        .write_all(b"history\nquit\n")?;
    let output = second.wait_with_output()?;
    assert!(output.status.success());
    assert!(String::from_utf8(output.stdout)?.contains("Review"));
    Ok(())
}
