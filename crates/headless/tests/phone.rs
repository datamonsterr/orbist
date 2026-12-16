#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/handset.rs"]
mod handset;
mod support;

use anyhow::{Context, Result};
use futures_util::StreamExt as _;
use handset::Handset;
use handset::exchange;
use orbist_protocol::{LocalReply, LocalRequest};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_tungstenite::tungstenite::{Error, Message};

fn delayed_agent(folder: &std::path::Path) -> std::path::PathBuf {
    let release = folder.join("release");
    let started = folder.join("started");
    support::agent(
        folder,
        &format!(
            r#"
read line
echo $$ >> '{}'
while [ ! -f '{}' ]; do /bin/sleep 0.02; done
echo '{{"type":"result","is_error":false,"session_id":"s1","result":"private result"}}'
"#,
            started.display(),
            release.display()
        ),
    )
}

#[tokio::test]
async fn apps_join_write_once_and_lose_access_on_removal() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let state = folder.path().join("state");
    let programs = delayed_agent(folder.path());
    let (_home, _) = support::coordinator(&state, &programs, &["--phone-listen", "127.0.0.1:0"]);
    let mut local = support::Client::connect(&state);
    let LocalReply::Output(output) = local.call(&LocalRequest::InvitePhone) else {
        anyhow::bail!("no invitation")
    };
    let link = output["link"].as_str().context("no link")?;
    assert!(link.starts_with("orbist://join?as=view&at="));
    let part = |prefix: &str| {
        link.split('&')
            .find_map(|p| p.strip_prefix(prefix))
            .context("missing link field")
    };
    let address = part("at=")?.parse()?;
    let pin = part("key=")?;
    let code = part("code=")?;
    assert_eq!((pin.len(), code.len()), (43, 43));
    let phone = Handset::new();
    let mut tls = phone.dial(address, pin).await?;
    tls.write_all(b"GET /connection HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await?;
    let mut response = String::new();
    tls.read_to_string(&mut response).await?;
    assert!(response.starts_with("HTTP/1.1 426"));
    let paired = phone.pair(address, pin, code).await?;
    assert!(paired.starts_with("HTTP/1.1 201"), "{paired}");
    assert_eq!(
        serde_json::from_str::<Value>(paired.split_once("\r\n\r\n").context("no pair body")?.1)?,
        json!({"kind":"view","deviceId":pin})
    );
    let hello = json!({"t":"hello","as":"view","system":"android","protocolVersion":"16.0.0"});
    let mut ws = phone.connect(address, pin).await?;
    let welcome = exchange(&mut ws, hello.clone()).await?;
    assert_eq!(welcome["t"], "welcome");
    assert_eq!(welcome["protocolVersion"], "16.0.0");
    let board = json!({"t":"invoke","id":1,"channel":"inf:tasks:board","args":[]});
    assert_eq!(
        exchange(&mut ws, board.clone()).await?["value"]["tasks"],
        json!([])
    );
    let forbidden = json!({"t":"invoke","id":2,"channel":"inf:home-update:install","args":[]});
    assert_eq!(exchange(&mut ws, forbidden).await?["ok"], false);
    let mut send = json!({"t":"invoke","id":3,"channel":"inf:converse","args":[{"text":"review the notes","images":[],"key":"outbox-1"}]});
    assert_eq!(exchange(&mut ws, send.clone()).await?["value"]["ok"], true);
    drop(ws);
    let mut ws = phone.connect(address, pin).await?;
    exchange(&mut ws, hello).await?;
    send["id"] = json!(4);
    assert_eq!(exchange(&mut ws, send).await?["value"]["ok"], true);
    let snapshot = exchange(&mut ws, board).await?;
    let tasks = snapshot["value"]["tasks"].as_array().context("no tasks")?;
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["title"], "review the notes");
    let view = local.view_after(&LocalRequest::View);
    assert_eq!(view.mates.iter().map(|m| m.crew.len()).sum::<usize>(), 1);
    local.until(|_| folder.path().join("started").exists());
    let device = orbist_mobile::tls::pin(&phone.certificate)?;
    assert_eq!(
        local.call(&LocalRequest::RemovePhone { device }),
        LocalReply::Done
    );
    let view = local.until(|view| {
        view.runs
            .iter()
            .any(|run| run.status == orbist_protocol::CrewStatus::Failed)
    });
    assert!(view.runs[0].detail.contains("revoked"), "{:?}", view.runs);
    assert_eq!(
        std::fs::read_to_string(folder.path().join("started"))?
            .lines()
            .count(),
        1
    );
    std::fs::write(folder.path().join("release"), "")?;
    assert!(!serde_json::to_string(&view)?.contains("private result"));
    let error = phone.connect(address, pin).await.unwrap_err();
    assert!(
        matches!(error.downcast_ref::<Error>(), Some(Error::Http(reply)) if reply.status() == 401)
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let frame = ws.next().await.context("missing removal notice")??;
            if let Message::Close(Some(close)) = frame {
                assert_eq!(u16::from(close.code), 4401);
                break;
            }
            anyhow::ensure!(
                serde_json::from_str::<Value>(frame.to_text()?)?["t"] == "push",
                "unexpected response"
            );
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    Ok(())
}
