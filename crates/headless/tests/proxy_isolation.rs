#![cfg(unix)]

use std::{env, ffi::OsString, fs, os::unix::fs::PermissionsExt, process::Command};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const POISON: &[(&str, &str)] = &[
    ("ANTHROPIC_API_KEY", "sk-ant-proxy-poison"),
    ("OPENAI_API_KEY", "sk-openai-proxy-poison"),
    ("CODEX_HOME", "/poison/proxy-codex"),
    ("CLAUDE_CONFIG_DIR", "/poison/proxy-claude"),
    ("GEMINI_API_KEY", "AIza-proxy-poison"),
    ("PI_CODING_AGENT_DIR", "/poison/proxy-pi"),
    ("ORBIST_PI_API_KEY", "pi-proxy-poison"),
    ("AWS_ACCESS_KEY_ID", "AKIA-PROXY-POISON"),
    ("UNEXPECTED_AMBIENT_SECRET", "proxy-ambient-secret"),
];

#[test]
fn mcp_proxy_relay_strips_ambient_provider_env() -> Result {
    if env::var_os("ORBIST_PROXY_POISON_CHILD").is_none() {
        let mut cmd = Command::new(env::current_exe()?);
        cmd.args([
            "--exact",
            "mcp_proxy_relay_strips_ambient_provider_env",
            "--nocapture",
        ])
        .env("ORBIST_PROXY_POISON_CHILD", "1")
        .env("PATH", ".:/usr/bin::relative:/bin");
        for &(k, v) in POISON {
            cmd.env(k, v);
        }
        let out = cmd.output()?;
        assert!(
            out.status.success(),
            "proxy test failed:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        return Ok(());
    }

    let temp = tempfile::tempdir()?;
    let dump = temp.path().join("env.txt");
    let server = temp.path().join("fake-mcp");
    fs::write(
        &server,
        format!("#!/bin/sh\n/usr/bin/env > '{}'\nexit 0\n", dump.display()),
    )?;
    fs::set_permissions(&server, fs::Permissions::from_mode(0o755))?;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let code = rt.block_on(orbist_headless::proxy::relay(
        &[OsString::from(&server)],
        || None,
        |_, _| None,
        |_| {},
    ))?;
    rt.shutdown_background();
    assert_eq!(code, 0);

    let captured = fs::read_to_string(&dump)?;
    assert!(captured.lines().any(|line| line == "PATH=/usr/bin:/bin"));
    for &(k, v) in POISON {
        assert!(
            !captured.lines().any(|l| l.starts_with(&format!("{k}="))),
            "leaked {k}"
        );
        assert!(!captured.contains(v), "leaked value {v}");
    }
    Ok(())
}

#[tokio::test]
async fn malformed_response_stops_server_descendants() -> Result {
    let temp = tempfile::tempdir()?;
    let marker = temp.path().join("survived");
    let result = orbist_headless::proxy::relay(
        &[
            "/bin/sh".into(),
            "-c".into(),
            r#"(/bin/sleep 1; echo survived > "$1") & echo invalid; wait"#.into(),
            "server".into(),
            marker.clone().into_os_string(),
        ],
        || None,
        |_, _| None,
        |_| {},
    )
    .await;
    assert_eq!(
        result.err().ok_or("expected proxy failure")?.to_string(),
        "invalid MCP JSON"
    );
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    assert!(!marker.exists());
    Ok(())
}
