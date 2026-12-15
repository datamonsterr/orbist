#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use orbist_system1::PrunePolicy;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdout, Command, Stdio},
};

#[test]
fn relay_fixture() {
    let Ok(server) = std::env::var("TEST_MCP_SERVER") else {
        return;
    };
    let budget: u32 = std::env::var("TEST_MCP_BUDGET")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let mut pages = 0;
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(orbist_headless::proxy::relay(
            &["/bin/sh".into(), "-c".into(), server.into()],
            || {
                pages += 1;
                (pages <= 2).then(|| PrunePolicy {
                    max_bytes: budget,
                    required: vec!["keep".into()],
                    called: vec![],
                })
            },
            |id, text| {
                (std::env::var("TEST_MCP_RESULTS").is_ok() && text.len() > 20)
                    .then(|| format!("short({id}, {} bytes)", text.len()))
            },
            |delivery| {
                assert!(delivery.original.len() > delivery.id.len());
                eprintln!("saved {}", delivery.id);
            },
        ));
    std::process::exit(result.unwrap_or(90))
}

fn start(server: &str) -> (Child, BufReader<ChildStdout>) {
    start_with(server, &[])
}

fn start_with(server: &str, env: &[(&str, &str)]) -> (Child, BufReader<ChildStdout>) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .envs(env.iter().copied())
        .args([
            "--exact",
            "relay_fixture",
            "--nocapture",
            "--test-threads=2",
        ])
        .env("TEST_MCP_SERVER", server)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    assert_eq!(line(&mut out), "\n");
    assert_eq!(line(&mut out), "running 1 test\n");
    (child, out)
}

fn line(out: &mut impl BufRead) -> String {
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    line
}

#[test]
fn relay_paginated_tools() {
    let keep =
        r#"{"name":"keep","inputSchema": { "type":"object", "minimum":1.00000000000000001 }}"#;
    let hidden = r#"{"name":"hidden","inputSchema":{"type":"object"}}"#;
    let other = r#"{"name":"other","inputSchema":{"type":"object"}}"#;
    let page = |id: &str, tools: &str| {
        format!(
            r#"{{"jsonrpc":"2.0","id":{id},"result":{{"tools":[{tools}],"nextCursor":"opaque"}}}}"#
        )
    };
    let changed = r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#;
    let error = r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"invalid"}}"#;
    let server_request = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let first = page("1", &format!("{keep},{hidden}"));
    let second = page("\"1\"", &format!("{hidden},{other}"));
    let third = page("3", &format!("{other},{hidden}"));
    let server = format!(
        r#"
read_request() {{ IFS= read -r msg && printf '%s\n' "$msg" >&2; }}
read_request && echo '{server_request}'
read_request && echo '{first}'
read_request && echo '{error}' && echo '{changed}'
read_request && echo '{second}'
read_request && echo '{third}'
cat >&2
"#
    );
    let (mut child, mut out) = start(&server);
    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"hidden"}}"#,
        r#"{"jsonrpc":"2.0","id":"1","method":"tools/list","params":{"cursor":"opaque"}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
    ];
    let expected = [
        server_request.into(),
        page("1", keep),
        error.into(),
        page("\"1\"", hidden),
        third,
    ];
    for (i, request) in requests.iter().enumerate() {
        writeln!(child.stdin.as_mut().unwrap(), "{request}").unwrap();
        assert_eq!(line(&mut out), format!("{}\n", expected[i]));
        if i == 2 {
            assert_eq!(line(&mut out), format!("{changed}\n"));
        }
    }
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let stderr = String::from_utf8(result.stderr).unwrap();
    assert_eq!(
        stderr
            .lines()
            .filter(|l| l.starts_with('{'))
            .collect::<Vec<_>>(),
        requests
    );
    assert_eq!(
        stderr
            .lines()
            .filter(|l| l.starts_with("saved"))
            .collect::<Vec<_>>(),
        ["saved 1", "saved \"1\""]
    );
}

#[test]
fn preserve_proxy_protocol() {
    let (mut child, mut out) = start("echo log >&2; cat; exit 17");
    let messages = [
        "{\"jsonrpc\":\"2.0\",\"error\":{\"code\":-32700,\"message\":\"parse error\"}}\n",
        " { \"jsonrpc\":\"2.0\", \"id\":1, \"method\":\"initialize\" }\r\n",
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\",\"params\":{\"requestId\":3}}\n",
        "{ \"method\":\"custom/unknown\", \"jsonrpc\":\"2.0\" }\n",
    ];
    for msg in messages {
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(msg.as_bytes())
            .unwrap();
        assert_eq!(line(&mut out), msg);
    }
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(17));
    assert_eq!(result.stderr, b"log\n");
}

#[test]
fn reject_malformed_frames() {
    let ping = r#"{"jsonrpc":"2.0","method":"ping"}"#;
    let large = format!("{ping}{}\n", " ".repeat((8 << 20) - ping.len()));
    for msg in [
        &large[..],
        "{}\n",
        "not json\n",
        r#"{"jsonrpc":"2.0","method":"ping"}"#,
    ] {
        let (mut child, mut out) =
            start(r#"echo '{"jsonrpc":"2.0","method":"ready","id":'$$'}'; cat"#);
        let ready: serde_json::Value = serde_json::from_str(&line(&mut out)).unwrap();
        assert_eq!(ready["method"], "ready");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(msg.as_bytes())
            .unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(90));
        assert_eq!(line(&mut out), "");
        #[cfg(target_os = "linux")]
        assert!(!std::path::Path::new(&format!("/proc/{}", ready["id"])).exists());
    }
}

#[test]
fn reject_bad_server_output_with_open_stdin() {
    let (mut child, mut out) = start("echo bad; cat");
    let _open = child.stdin.take();
    assert_eq!(child.wait().unwrap().code(), Some(90));
    assert_eq!(line(&mut out), "");
}

#[test]
fn invalidate_pending_discovery() {
    let changed = r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#;
    let stale = r#"{"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"stale","inputSchema":{"type":"object"}}]}}"#;
    let (mut child, mut out) = start(&format!(
        "read -r msg && echo '{changed}' && echo '{stale}'"
    ));
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n")
        .unwrap();
    assert_eq!(line(&mut out), format!("{changed}\n"));
    assert_eq!(line(&mut out), format!("{stale}\n"));
    let _open = child.stdin.take();
    assert!(child.wait().unwrap().success());
}

#[test]
fn relay_compacts_only_replaceable_tool_results() {
    let long = "x".repeat(64);
    let reply = |id: u32, extra: &str, content: &str| {
        format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{{extra}"content":[{content}]}}}}"#)
    };
    let text = format!(r#"{{"type":"text","text":"{long}"}}"#);
    let image = r#"{"type":"image","data":"AAAA","mimeType":"image/png"}"#;
    let replaced = reply(
        5,
        "",
        &format!(r#"{{"type":"text","text":"short(5/0, 64 bytes)"}},{image}"#),
    );
    let failed = reply(6, r#""isError":true,"#, &text);
    let structured = reply(7, r#""structuredContent":{"a":1},"#, &text);
    let unrequested = reply(99, "", &text);
    let sent = [
        reply(5, "", &format!("{text},{image}")),
        failed.clone(),
        structured.clone(),
        unrequested.clone(),
    ];
    let server = format!(
        r#"
for i in 1 2 3; do IFS= read -r msg; done
echo '{}'
echo '{}'
echo '{}'
echo '{}'
cat >&2
"#,
        sent[0], sent[1], sent[2], sent[3]
    );
    let (mut child, mut out) = start_with(&server, &[("TEST_MCP_RESULTS", "1")]);
    for id in 5..=7 {
        writeln!(
            child.stdin.as_mut().unwrap(),
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"t"}}}}"#
        )
        .unwrap();
    }
    let seen: serde_json::Value = serde_json::from_str(&line(&mut out)).unwrap();
    assert_eq!(
        seen,
        serde_json::from_str::<serde_json::Value>(&replaced).unwrap()
    );
    assert_eq!(line(&mut out), format!("{failed}\n"));
    assert_eq!(line(&mut out), format!("{structured}\n"));
    assert_eq!(line(&mut out), format!("{unrequested}\n"));
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
}

fn ranked(prior: Option<&str>) -> String {
    let alpha = r#"{"name":"alpha_tool","inputSchema":{"type":"object"}}"#;
    let deploy = r#"{"name":"deploy_service","description":"Deploy a service","inputSchema":{"type":"object"}}"#;
    let list = format!(r#"{{"jsonrpc":"2.0","id":2,"result":{{"tools":[{alpha},{deploy}]}}}}"#);
    let server = format!("for i in 1 2; do IFS= read -r msg; done; echo '{list}'; cat >&2");
    let (mut child, mut out) = start_with(&server, &[("TEST_MCP_BUDGET", "100")]);
    let call = match prior {
        Some(task) => format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"run","arguments":{{"goal":"{task}"}}}}}}"#
        ),
        None => r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.into(),
    };
    writeln!(child.stdin.as_mut().unwrap(), "{call}").unwrap();
    writeln!(
        child.stdin.as_mut().unwrap(),
        r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list"}}"#
    )
    .unwrap();
    let kept = line(&mut out);
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    kept
}

#[test]
fn relay_keeps_the_tools_the_session_makes_relevant() {
    let without = ranked(None);
    assert!(without.contains("alpha_tool") && !without.contains("deploy_service"));
    let with = ranked(Some("deploy the service now"));
    assert!(with.contains("deploy_service") && !with.contains("alpha_tool"));
}
