#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/handset.rs"]
mod handset;
#[path = "support/ports.rs"]
#[allow(dead_code)]
mod ports;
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

struct Line {
    ws: handset::Socket,
    next: u64,
}

impl Line {
    async fn call(&mut self, channel: &str, args: Value) -> Result<Value> {
        self.next += 1;
        let frame = json!({"t":"invoke","id":self.next,"channel":channel,"args":args});
        exchange(&mut self.ws, frame).await
    }

    async fn read(&mut self, channel: &str, args: Value) -> Result<Value> {
        let reply = self.call(channel, args).await?;
        anyhow::ensure!(reply["ok"] == true, "{channel} was refused");
        Ok(reply["value"].clone())
    }

    async fn ask(&mut self, text: &str, project: Option<&str>, key: &str) -> Result<Value> {
        let mut ask = json!({"text":text,"images":[],"key":key});
        if let Some(project) = project {
            ask["focusedProjectId"] = json!(project);
        }
        self.call("inf:converse", json!([ask])).await
    }

    async fn thread(&mut self, query: Value) -> Result<Value> {
        self.read("inf:conversation:thread", json!([query])).await
    }
}

const HELLO: &str = r#"{"t":"hello","as":"view","system":"android","protocolVersion":"16.0.0"}"#;

fn invite(local: &mut support::Client) -> Result<(std::net::SocketAddr, String, String)> {
    let LocalReply::Output(output) = local.call(&LocalRequest::InvitePhone) else {
        anyhow::bail!("no invitation")
    };
    let link = output["link"].as_str().context("no link")?;
    let part = |prefix: &str| {
        link.split('&')
            .find_map(|p| p.strip_prefix(prefix))
            .map(str::to_owned)
            .context("missing link field")
    };
    Ok((part("at=")?.parse()?, part("key=")?, part("code=")?))
}

async fn join(phone: &Handset, address: std::net::SocketAddr, pin: &str) -> Result<(Line, Value)> {
    let mut ws = phone.connect(address, pin).await?;
    let welcome = exchange(&mut ws, serde_json::from_str(HELLO)?).await?;
    anyhow::ensure!(welcome["t"] == "welcome", "no welcome");
    Ok((Line { ws, next: 0 }, welcome))
}

async fn project(
    local: &mut support::Client,
    line: &mut Line,
    root: &std::path::Path,
    folder: &str,
) -> Result<String> {
    let ids = |board: &Value| -> Vec<String> {
        board["projects"].as_array().map_or_default(|all| {
            all.iter()
                .filter_map(|p| p["id"].as_str().map(str::to_owned))
                .collect()
        })
    };
    let before = ids(&line.read("inf:tasks:board", json!([])).await?);
    let path = root.join(folder);
    std::fs::create_dir_all(&path)?;
    assert_eq!(
        local.call(&LocalRequest::AddProject {
            folder: path.display().to_string(),
            goal: format!("{folder} work"),
        }),
        LocalReply::Done
    );
    for _ in 0..50 {
        let after = ids(&line.read("inf:tasks:board", json!([])).await?);
        let added: Vec<_> = after
            .into_iter()
            .filter(|id| !before.contains(id))
            .collect();
        if let [id] = added.as_slice() {
            return Ok(id.clone());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    anyhow::bail!("project {folder} never reached the phone")
}

fn said(page: &Value) -> Vec<String> {
    page["rounds"].as_array().map_or_default(|rounds| {
        rounds
            .iter()
            .filter_map(|r| r["you"].as_str().map(str::to_owned))
            .collect()
    })
}

struct Workspace {
    folder: tempfile::TempDir,
    _home: support::Running,
    local: support::Client,
    phone: Handset,
    address: std::net::SocketAddr,
    pin: String,
    line: Line,
    welcome: Value,
    garden: String,
    observatory: String,
}

const GARDEN: [&str; 3] = [
    "water the tomatoes",
    "label the seed trays",
    "order more mulch",
];
const SKY: [&str; 2] = ["align the finder scope", "log the lunar transit"];
const GLOBAL: &str = "summarise the week";

async fn workspace() -> Result<Workspace> {
    seeded(true).await
}

async fn seeded(asks: bool) -> Result<Workspace> {
    let folder = tempfile::tempdir()?;
    let state = folder.path().join("state");
    let (home, _) = support::coordinator(&state, folder.path(), &["--phone-listen", "127.0.0.1:0"]);
    let mut local = support::Client::connect(&state);
    let (address, pin, code) = invite(&mut local)?;
    let phone = Handset::new();
    let paired = phone.pair(address, &pin, &code).await?;
    anyhow::ensure!(paired.starts_with("HTTP/1.1 201"), "pairing failed");
    let (mut line, welcome) = join(&phone, address, &pin).await?;
    if !asks {
        return Ok(Workspace {
            folder,
            _home: home,
            local,
            phone,
            address,
            pin,
            line,
            welcome,
            garden: String::new(),
            observatory: String::new(),
        });
    }
    let garden = project(&mut local, &mut line, folder.path(), "garden").await?;
    let observatory = project(&mut local, &mut line, folder.path(), "observatory").await?;
    assert!(garden != observatory, "two projects share an id");
    for (n, text) in GARDEN.iter().enumerate() {
        let sent = line
            .ask(text, Some(&garden), &format!("garden-{n}"))
            .await?;
        assert_eq!(sent["value"]["ok"], true, "garden ask {n}");
    }
    for (n, text) in SKY.iter().enumerate() {
        let sent = line
            .ask(text, Some(&observatory), &format!("sky-{n}"))
            .await?;
        assert_eq!(sent["value"]["ok"], true, "observatory ask {n}");
    }
    assert_eq!(
        line.ask(GLOBAL, None, "global-0").await?["value"]["ok"],
        true
    );
    assert_eq!(
        line.ask(GARDEN[0], Some(&garden), "garden-0").await?["value"]["ok"],
        true
    );
    Ok(Workspace {
        folder,
        _home: home,
        local,
        phone,
        address,
        pin,
        line,
        welcome,
        garden,
        observatory,
    })
}

#[tokio::test]
async fn authenticated_welcome_names_workspace_and_keyed_ask_support() -> Result<()> {
    let w = seeded(false).await?;
    let changes: Vec<&str> = w.welcome["changes"]
        .as_array()
        .context("welcome lists no changes")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for wanted in ["orbist-workspace-v1", "orbist-keyed-asks-v1"] {
        assert!(
            changes.contains(&wanted),
            "welcome lacks {wanted}: {changes:?}"
        );
    }
    assert!(changes.contains(&"removal-notice"), "{changes:?}");
    assert_eq!(w.welcome["protocolVersion"], "16.0.0");
    Ok(())
}

#[tokio::test]
async fn pairing_id_is_opaque_stable_on_reconnect_and_new_on_repair() -> Result<()> {
    let mut w = seeded(false).await?;
    let first = w.welcome["orbistPairingId"]
        .as_str()
        .context("welcome carries no orbistPairingId string")?
        .to_owned();
    assert!(!first.is_empty() && first.len() <= 256, "pairing id length");
    let device = orbist_mobile::tls::pin(&w.phone.certificate)?;
    assert!(
        first != device && first != w.pin,
        "pairing id repeats a TLS pin"
    );
    assert!(
        !first.contains(&device) && !first.contains(&w.pin),
        "pairing id embeds a TLS pin"
    );
    drop(w.line);
    let (reconnect_line, again) = join(&w.phone, w.address, &w.pin).await?;
    assert!(
        again["orbistPairingId"].as_str() == Some(first.as_str()),
        "pairing id changed on reconnect"
    );
    drop(reconnect_line);
    assert_eq!(
        w.local.call(&LocalRequest::RemovePhone {
            device: device.clone()
        }),
        LocalReply::Done
    );
    let (address, pin, code) = invite(&mut w.local)?;
    let paired = w.phone.pair(address, &pin, &code).await?;
    anyhow::ensure!(paired.starts_with("HTTP/1.1 201"), "pairing again failed");
    assert!(
        orbist_mobile::tls::pin(&w.phone.certificate)? == device,
        "the handset kept its TLS pin"
    );
    let (_line, renewed) = join(&w.phone, address, &pin).await?;
    let second = renewed["orbistPairingId"]
        .as_str()
        .context("renewed welcome carries no orbistPairingId")?;
    assert!(!second.is_empty(), "renewed pairing id is empty");
    assert!(second != first, "pairing id survived a new grant");
    assert!(
        !second.contains(&code) && !first.contains(&code),
        "pairing id embeds the invitation code"
    );
    Ok(())
}

#[tokio::test]
async fn conversation_history_is_scoped_by_project() -> Result<()> {
    let mut w = workspace().await?;
    let (garden, sky) = (w.garden.clone(), w.observatory.clone());
    let mut focused = said(
        &w.line
            .thread(json!({"projectId":garden,"limit":50}))
            .await?,
    );
    focused.sort();
    let mut expected: Vec<String> = GARDEN.iter().map(|s| (*s).to_owned()).collect();
    expected.sort();
    assert_eq!(
        focused, expected,
        "Garden shows only its own asks, once each"
    );
    let mut other = said(&w.line.thread(json!({"projectId":sky,"limit":50})).await?);
    other.sort();
    let mut expected: Vec<String> = SKY.iter().map(|s| (*s).to_owned()).collect();
    expected.sort();
    assert_eq!(other, expected, "Observatory shows only its own asks");
    let everything = said(&w.line.thread(json!({"limit":50})).await?);
    for text in GARDEN.iter().chain(SKY.iter()).chain([GLOBAL].iter()) {
        assert_eq!(
            everything.iter().filter(|t| t == text).count(),
            1,
            "All projects shows {text} once"
        );
    }
    let mut back = said(
        &w.line
            .thread(json!({"projectId":garden,"limit":50}))
            .await?,
    );
    back.sort();
    assert_eq!(back, focused);
    let page = w.line.thread(json!({"projectId":sky,"limit":50})).await?;
    for round in page["rounds"].as_array().context("no rounds")? {
        assert!(round["id"].is_string(), "round without an id");
        assert!(round["at"].is_u64(), "round without a time");
    }
    Ok(())
}

#[tokio::test]
async fn conversation_refuses_an_unknown_project_scope() -> Result<()> {
    let mut w = workspace().await?;
    let unknown = w
        .line
        .call(
            "inf:conversation:thread",
            json!([{"projectId":"no-such-project","limit":5}]),
        )
        .await?;
    assert_eq!(
        unknown["ok"], false,
        "an unknown project must not fall back to all projects"
    );
    let wrong = w
        .line
        .call(
            "inf:conversation:thread",
            json!([{"projectId":7,"limit":5}]),
        )
        .await?;
    assert_eq!(wrong["ok"], false, "a project id is a string");
    Ok(())
}

#[tokio::test]
async fn conversation_pages_tied_times_without_gaps_or_repeats() -> Result<()> {
    let mut w = workspace().await?;
    let all = said(&w.line.thread(json!({"limit":50})).await?);
    assert_eq!(
        all.len(),
        GARDEN.len() + SKY.len() + 1,
        "one round per distinct ask"
    );
    let mut seen: Vec<String> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    let mut before: Option<Value> = None;
    let mut last_at: Option<u64> = None;
    for _ in 0..20 {
        let mut query = json!({"limit":2});
        if let Some(cursor) = &before {
            query["before"] = cursor.clone();
        }
        let page = w.line.thread(query).await?;
        let rounds = page["rounds"].as_array().context("no rounds")?.clone();
        assert!(rounds.len() <= 2, "a page holds at most its limit");
        for round in &rounds {
            let at = round["at"].as_u64().context("round without a time")?;
            assert!(
                last_at.is_none_or(|newer| at <= newer),
                "pages run newest to oldest"
            );
            last_at = Some(at);
            let id = round["id"]
                .as_str()
                .context("round without an id")?
                .to_owned();
            assert!(!ids.contains(&id), "a round came back twice");
            ids.push(id);
            seen.push(round["you"].as_str().unwrap_or_default().to_owned());
        }
        if page["more"] != true {
            break;
        }
        let oldest = rounds
            .last()
            .context("more pages promised after an empty page")?;
        before = Some(json!({"at":oldest["at"],"id":oldest["id"]}));
    }
    let (mut seen, mut all) = (seen, all);
    seen.sort();
    all.sort();
    assert_eq!(seen, all, "paging by two reads every round exactly once");
    Ok(())
}

#[tokio::test]
async fn conversation_limit_bounds_the_first_page() -> Result<()> {
    let mut w = workspace().await?;
    let page = w
        .line
        .thread(json!({"projectId":w.garden.clone(),"limit":1}))
        .await?;
    assert_eq!(said(&page).len(), 1, "limit 1 returns one round");
    assert_eq!(page["more"], true, "Garden has earlier rounds");
    let cursor = &page["rounds"][0];
    let rest = w
        .line
        .thread(json!({"projectId":w.garden.clone(),"limit":50,"before":{"at":cursor["at"],"id":cursor["id"]}}))
        .await?;
    assert_eq!(
        said(&rest).len(),
        GARDEN.len() - 1,
        "the cursor round is not repeated"
    );
    assert_eq!(rest["more"], false);
    assert!(
        !said(&rest).iter().any(|t| SKY.contains(&t.as_str())),
        "paging stays in scope"
    );
    Ok(())
}

#[tokio::test]
async fn task_search_finds_titles_and_reports_no_matches() -> Result<()> {
    let mut w = workspace().await?;
    let found = w.line.read("inf:tasks:search", json!(["lunar"])).await?;
    let found = found.as_array().context("search returns a list")?;
    let titles: Vec<&str> = found.iter().filter_map(|t| t["title"].as_str()).collect();
    assert_eq!(titles, [SKY[1]], "lunar finds its single task");
    assert_eq!(
        found[0]["projectId"],
        json!(w.observatory),
        "found in its project"
    );
    assert!(found[0]["id"].is_string(), "a found task has an id to open");
    let upper = w.line.read("inf:tasks:search", json!(["LUNAR"])).await?;
    assert_eq!(upper, Value::Array(found.clone()), "search ignores case");
    let none = w
        .line
        .read("inf:tasks:search", json!(["zzqx-nothing-matches"]))
        .await?;
    assert_eq!(none, json!([]), "no match is an empty list, not a refusal");
    let empty = w.line.read("inf:tasks:search", json!([""])).await?;
    assert_eq!(empty, json!([]), "empty text finds nothing");
    let long = w
        .line
        .call("inf:tasks:search", json!(["x".repeat(201)]))
        .await?;
    assert_eq!(long["ok"], false, "search text is at most 200 characters");
    let most = w
        .line
        .call("inf:tasks:search", json!(["\u{1F52D}".repeat(100)]))
        .await?;
    assert_eq!(most["ok"], true, "200 UTF-16 units are allowed");
    assert_eq!(most["value"], json!([]));
    let accents = w
        .line
        .call("inf:tasks:search", json!(["\u{e9}".repeat(200)]))
        .await?;
    assert_eq!(accents["ok"], true, "200 two-byte characters are allowed");
    let over = w
        .line
        .call("inf:tasks:search", json!(["\u{1F52D}".repeat(101)]))
        .await?;
    assert_eq!(over["ok"], false, "202 UTF-16 units are refused");
    let shape = w
        .line
        .call("inf:tasks:search", json!([{"text":"lunar"}]))
        .await?;
    assert_eq!(shape["ok"], false, "search takes one string");
    Ok(())
}

#[tokio::test]
async fn keyed_ask_is_not_repeated_across_reconnects_or_moved_by_its_key() -> Result<()> {
    let mut w = workspace().await?;
    let garden = w.garden.clone();
    let sky = w.observatory.clone();
    for _ in 0..2 {
        w.line.ws.close(None).await.ok();
        w.line = join(&w.phone, w.address, &w.pin).await?.0;
        let again = w.line.ask(SKY[1], Some(&sky), "sky-1").await?;
        assert_eq!(
            again["value"]["ok"], true,
            "a repeated ask with the same key is acknowledged"
        );
    }
    let rounds = said(&w.line.thread(json!({"projectId":sky,"limit":50})).await?);
    assert_eq!(
        rounds.iter().filter(|t| *t == SKY[1]).count(),
        1,
        "one task after two reconnects"
    );
    let moved = w.line.ask(SKY[1], Some(&garden), "sky-1").await?;
    assert!(
        moved["value"]["ok"] != true,
        "a key reused for another project is refused"
    );
    let reworded = w.line.ask("point at the moon", Some(&sky), "sky-1").await?;
    assert!(
        reworded["value"]["ok"] != true,
        "a key reused with other words is refused"
    );
    let garden_rounds = said(
        &w.line
            .thread(json!({"projectId":garden,"limit":50}))
            .await?,
    );
    assert!(
        !garden_rounds.iter().any(|t| t == SKY[1]),
        "the ask stays in its project"
    );
    let board = w.line.read("inf:tasks:board", json!([])).await?;
    let titles: Vec<&str> = board["tasks"]
        .as_array()
        .context("no tasks")?
        .iter()
        .filter_map(|t| t["title"].as_str())
        .collect();
    assert_eq!(titles.iter().filter(|t| **t == SKY[1]).count(), 1);
    assert!(!titles.contains(&"point at the moon"));
    assert_eq!(titles.len(), GARDEN.len() + SKY.len() + 1);
    Ok(())
}

struct RestartRetryCheck<'a> {
    state: &'a std::path::Path,
    phone: &'a Handset,
    address: std::net::SocketAddr,
    pin: &'a str,
    pairing: &'a str,
    garden: &'a str,
    sky: &'a str,
    text: &'a str,
    ask: Value,
    held: &'a Value,
    round: &'a Value,
}

async fn verify_retried_ask_after_restart(check: RestartRetryCheck<'_>) -> Result<()> {
    let RestartRetryCheck {
        state,
        phone,
        address,
        pin,
        pairing,
        garden,
        sky,
        text,
        ask,
        held,
        round,
    } = check;
    let mut local = support::Client::connect(state);
    let (mut line, welcome) = join(phone, address, pin).await?;
    assert!(
        welcome["orbistPairingId"].as_str() == Some(pairing),
        "the pairing id changed across a coordinator restart"
    );
    let retried = line.call("inf:converse", ask).await?;
    assert_eq!(retried["ok"], true, "the retry is answered");
    assert_eq!(retried["value"]["ok"], true, "the retry is accepted");
    let after = line.read("inf:tasks:board", json!([])).await?["tasks"].clone();
    let after = after.as_array().context("no tasks")?;
    assert_eq!(
        after.len(),
        1,
        "the retry after restart made no second task"
    );
    for field in ["id", "projectId", "title", "createdAt"] {
        assert_eq!(
            after[0][field], held[field],
            "{field} changed across restart"
        );
    }
    let view = local.view_after(&LocalRequest::View);
    let crew: Vec<String> = view
        .mates
        .iter()
        .flat_map(|mate| mate.crew.iter().map(|c| c.title.clone()))
        .collect();
    assert_eq!(crew, [text], "the coordinator holds one task");
    let thread = line.thread(json!({"projectId":garden,"limit":50})).await?;
    assert_eq!(said(&thread), [text], "Garden's history holds the ask once");
    for field in ["id", "at"] {
        assert_eq!(
            thread["rounds"][0][field], round[field],
            "the round's {field} changed across restart"
        );
    }
    let sky_rounds = said(&line.thread(json!({"projectId":sky,"limit":50})).await?);
    assert!(
        sky_rounds.is_empty(),
        "Observatory's history holds no Garden ask"
    );
    let garden_turn = line
        .read("inf:conversation:last-turn", json!([{"projectId":garden}]))
        .await?;
    assert_eq!(garden_turn["you"], text, "Garden's last turn is the ask");
    let sky_turn = line
        .read("inf:conversation:last-turn", json!([{"projectId":sky}]))
        .await?;
    assert!(
        !sky_turn.to_string().contains(text),
        "Observatory's last turn leaks Garden's text"
    );
    Ok(())
}

#[tokio::test]
async fn unread_text_ask_survives_restart_and_its_retry_lands_once_in_its_project() -> Result<()> {
    const TEXT: &str = "repot the basil before the frost";
    const KEY: &str = "restart-outbox-1";
    let folder = tempfile::tempdir()?;
    let state = folder.path().join("state");
    let listen = ports::free_address();
    let flags = ["--phone-listen", listen.as_str()];
    let (home, _) = support::coordinator(&state, folder.path(), &flags);
    let mut local = support::Client::connect(&state);
    let (address, pin, code) = invite(&mut local)?;
    let phone = Handset::new();
    let paired = phone.pair(address, &pin, &code).await?;
    anyhow::ensure!(paired.starts_with("HTTP/1.1 201"), "pairing failed");
    let (mut line, welcome) = join(&phone, address, &pin).await?;
    let pairing = welcome["orbistPairingId"]
        .as_str()
        .context("welcome carries no orbistPairingId string")?
        .to_owned();
    let garden = project(&mut local, &mut line, folder.path(), "garden").await?;
    let sky = project(&mut local, &mut line, folder.path(), "observatory").await?;
    let ask = json!([{"text":TEXT,"focusedProjectId":garden,"key":KEY}]);
    let frame = json!({"t":"invoke","id":99,"channel":"inf:converse","args":ask.clone()});
    futures_util::SinkExt::send(&mut line.ws, Message::text(frame.to_string())).await?;
    let crew = |view: &orbist_protocol::LocalView| -> Vec<String> {
        view.mates
            .iter()
            .flat_map(|mate| mate.crew.iter().map(|c| c.title.clone()))
            .collect()
    };
    let witnessed = local.until(|view| !crew(view).is_empty());
    assert_eq!(
        crew(&witnessed),
        [TEXT],
        "the unread ask made exactly one task"
    );
    drop(line);
    let (mut reader, _) = join(&phone, address, &pin).await?;
    let before = reader.read("inf:tasks:board", json!([])).await?["tasks"].clone();
    let before = before.as_array().context("no tasks")?;
    assert_eq!(before.len(), 1, "the second reader sees the one task");
    let held = before[0].clone();
    assert_eq!(held["title"], TEXT);
    assert_eq!(held["projectId"], json!(garden), "the ask went to Garden");
    let thread = reader
        .thread(json!({"projectId":garden,"limit":50}))
        .await?;
    assert_eq!(said(&thread), [TEXT], "Garden's history holds the ask once");
    let round = thread["rounds"][0].clone();
    assert!(round["id"].is_string(), "the round has an id");
    assert!(
        round["at"].as_u64().is_some_and(|at| at > 0),
        "the coordinator recorded when the ask arrived"
    );
    drop(reader);
    drop(local);
    drop(home);

    let (_home, _) = support::coordinator(&state, folder.path(), &flags);
    verify_retried_ask_after_restart(RestartRetryCheck {
        state: &state,
        phone: &phone,
        address,
        pin: &pin,
        pairing: &pairing,
        garden: &garden,
        sky: &sky,
        text: TEXT,
        ask,
        held: &held,
        round: &round,
    })
    .await
}

#[tokio::test]
async fn a_new_grant_for_the_same_phone_does_not_inherit_its_old_request_keys() -> Result<()> {
    const KEY: &str = "shared-outbox-key";
    const OLD: &str = "water the tomatoes";
    const NEW: &str = "sweep the observatory dome";
    let mut w = seeded(false).await?;
    let root = w.folder.path().to_owned();
    let garden = project(&mut w.local, &mut w.line, &root, "garden").await?;
    let sky = project(&mut w.local, &mut w.line, &root, "observatory").await?;
    let sent = w.line.ask(OLD, Some(&garden), KEY).await?;
    assert_eq!(
        sent["value"]["ok"], true,
        "the first grant's ask is accepted"
    );
    let first = w.welcome["orbistPairingId"]
        .as_str()
        .context("welcome carries no orbistPairingId string")?
        .to_owned();
    let device = orbist_mobile::tls::pin(&w.phone.certificate)?;
    assert_eq!(
        w.local.call(&LocalRequest::RemovePhone {
            device: device.clone()
        }),
        LocalReply::Done
    );
    let refused = w.phone.connect(w.address, &w.pin).await;
    assert!(refused.is_err(), "a revoked grant cannot connect");

    let (address, pin, code) = invite(&mut w.local)?;
    assert!(pin == w.pin, "the host kept its TLS pin");
    let paired = w.phone.pair(address, &pin, &code).await?;
    anyhow::ensure!(paired.starts_with("HTTP/1.1 201"), "pairing again failed");
    assert!(
        orbist_mobile::tls::pin(&w.phone.certificate)? == device,
        "the phone kept its TLS pin"
    );
    let old = w.line.call("inf:tasks:board", json!([])).await;
    assert!(
        !matches!(&old, Ok(reply) if reply["ok"] == true),
        "the revoked grant's socket still reads"
    );
    for round in 0..2 {
        let (mut line, welcome) = join(&w.phone, address, &pin).await?;
        assert!(
            welcome["orbistPairingId"]
                .as_str()
                .is_some_and(|id| id != first),
            "the new grant has its own pairing id"
        );
        let again = line.ask(NEW, Some(&sky), KEY).await?;
        assert_eq!(
            again["value"]["ok"], true,
            "round {round}: the new grant's ask is accepted"
        );
        w.line = line;
    }
    let board = w.line.read("inf:tasks:board", json!([])).await?;
    let tasks = board["tasks"].as_array().context("no tasks")?;
    let titled = |title: &str| {
        tasks
            .iter()
            .filter(|t| t["title"] == title)
            .collect::<Vec<_>>()
    };
    assert_eq!(titled(OLD).len(), 1, "the first grant delivered once");
    assert_eq!(
        titled(NEW).len(),
        1,
        "the new grant delivered once despite the reused key"
    );
    assert_eq!(titled(OLD)[0]["projectId"], json!(garden));
    assert_eq!(titled(NEW)[0]["projectId"], json!(sky));
    assert_eq!(tasks.len(), 2);
    let sky_rounds = said(&w.line.thread(json!({"projectId":sky,"limit":50})).await?);
    assert_eq!(
        sky_rounds,
        [NEW],
        "Observatory holds the new grant's ask once"
    );
    Ok(())
}

async fn assert_stale_or_malformed_focus_fails_closed(
    line: &mut Line,
    focus: Value,
    words: &[&str],
    stale_check: bool,
) -> Result<()> {
    let turn = line
        .call("inf:conversation:last-turn", json!([{"projectId":focus}]))
        .await?;
    if stale_check {
        assert_eq!(turn["ok"], true, "a stale focus can still warm up");
        assert!(
            turn["value"].is_null() || turn["value"] == json!({}),
            "a stale focus has no last turn"
        );
        let state = line
            .call("inf:conversation:state", json!([{"projectId":focus}]))
            .await?;
        assert_eq!(state["ok"], true, "a stale focus can read its state");
        assert_eq!(state["value"]["busy"], false, "a stale focus is not busy");
        let state_text = state.to_string();
        assert!(
            !words.iter().any(|word| state_text.contains(word)),
            "a stale focus shows another project's words"
        );
    }
    let turn_text = turn.to_string();
    assert!(
        !words.iter().any(|word| turn_text.contains(word)),
        "a stale or malformed focus shows a project's words"
    );
    let thread = line
        .call(
            "inf:conversation:thread",
            json!([{"projectId":focus,"limit":5}]),
        )
        .await?;
    assert_eq!(thread["ok"], false, "an invalid focus cannot read history");
    let key = if stale_check { "stale-1" } else { "stale-2" };
    let ask = line
        .call(
            "inf:converse",
            json!([{"text":"left on a stale focus","focusedProjectId":focus,"key":key}]),
        )
        .await?;
    assert!(
        ask["value"]["ok"] != true,
        "an ask to an invalid project is refused"
    );
    Ok(())
}

#[tokio::test]
async fn warmup_reads_with_a_stale_project_focus_leak_nothing_and_fail_closed() -> Result<()> {
    let mut w = workspace().await?;
    let root = w.folder.path().to_owned();
    let attic = project(&mut w.local, &mut w.line, &root, "attic").await?;
    let number: u64 = attic
        .strip_prefix("project/")
        .context("project ids read project/N")?
        .parse()?;
    assert_eq!(
        w.local
            .call(&LocalRequest::RemoveProject { project: number }),
        LocalReply::Done
    );
    let listed = |board: &Value| {
        board["projects"]
            .as_array()
            .is_some_and(|all| all.iter().any(|p| p["id"] == attic.as_str()))
    };
    for _ in 0..50 {
        if !listed(&w.line.read("inf:tasks:board", json!([])).await?) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    anyhow::ensure!(
        !listed(&w.line.read("inf:tasks:board", json!([])).await?),
        "the removed project is still listed"
    );
    let before = w.line.read("inf:tasks:board", json!([])).await?["tasks"]
        .as_array()
        .map_or(0, Vec::len);
    let words: Vec<&str> = GARDEN
        .iter()
        .chain(SKY.iter())
        .copied()
        .chain([GLOBAL])
        .collect();
    let (mut line, _) = join(&w.phone, w.address, &w.pin).await?;
    for stale in [json!(attic), json!("project/999999")] {
        assert_stale_or_malformed_focus_fails_closed(&mut line, stale, &words, true).await?;
    }
    for malformed in [json!(7), json!(["project/1"]), json!({"id":"project/1"})] {
        assert_stale_or_malformed_focus_fails_closed(&mut line, malformed, &words, false).await?;
    }
    let board = line.read("inf:tasks:board", json!([])).await?;
    let tasks = board["tasks"].as_array().context("no tasks")?;
    assert_eq!(tasks.len(), before, "no stale or malformed ask made work");
    let mut garden = said(
        &line
            .thread(json!({"projectId":w.garden.clone(),"limit":50}))
            .await?,
    );
    garden.sort();
    let mut expected: Vec<String> = GARDEN.iter().map(|s| (*s).to_owned()).collect();
    expected.sort();
    assert_eq!(garden, expected, "the same socket resumes a valid scope");
    let turn = line
        .read(
            "inf:conversation:last-turn",
            json!([{"projectId":w.garden.clone()}]),
        )
        .await?;
    assert!(
        turn["you"]
            .as_str()
            .is_some_and(|you| GARDEN.contains(&you)),
        "Garden's last turn is one of its asks"
    );
    Ok(())
}
async fn ended_without_revocation(ws: &mut handset::Socket) -> Result<()> {
    loop {
        let next = tokio::time::timeout(std::time::Duration::from_secs(10), ws.next())
            .await
            .context("the phone socket stayed open after the coordinator stopped")?;
        match next {
            None | Some(Err(_)) => return Ok(()),
            Some(Ok(Message::Close(close))) => {
                let code = close.map(|close| u16::from(close.code));
                anyhow::ensure!(
                    code.is_none_or(|code| [1000, 1001, 1011, 1012].contains(&code)),
                    "an orderly shutdown closed a paired phone socket with {code:?}"
                );
                return Ok(());
            }
            Some(Ok(frame)) if frame.is_text() => {
                let frame: Value = serde_json::from_str(frame.to_text()?)?;
                anyhow::ensure!(
                    frame["t"] == "push",
                    "an orderly shutdown sent {}",
                    frame["t"]
                );
            }
            Some(Ok(_)) => {}
        }
    }
}

#[tokio::test]
async fn orderly_shutdown_never_unpairs_open_phone_sockets_and_the_grant_reconnects() -> Result<()>
{
    let folder = tempfile::tempdir()?;
    let state = folder.path().join("state");
    let listen = ports::free_address();
    let flags = ["--phone-listen", listen.as_str()];
    let (home, _) = support::coordinator(&state, folder.path(), &flags);
    let mut local = support::Client::connect(&state);
    let (address, pin, code) = invite(&mut local)?;
    let phone = Handset::new();
    let paired = phone.pair(address, &pin, &code).await?;
    anyhow::ensure!(paired.starts_with("HTTP/1.1 201"), "pairing failed");
    let mut lines = Vec::new();
    for _ in 0..3 {
        lines.push(join(&phone, address, &pin).await?);
    }
    let pairing = lines[0].1["orbistPairingId"]
        .as_str()
        .context("no pairing id")?
        .to_owned();
    assert_eq!(
        lines[1].0.read("inf:tasks:board", json!([])).await?["tasks"],
        json!([])
    );
    assert_eq!(local.call(&LocalRequest::Shutdown), LocalReply::Done);
    let mut late = Vec::new();
    for _ in 0..50 {
        match phone.connect(address, &pin).await {
            Ok(ws) => late.push(ws),
            Err(error) => {
                anyhow::ensure!(
                    !matches!(error.downcast_ref::<Error>(), Some(Error::Http(reply)) if reply.status() == 401),
                    "a paired phone dialing during shutdown was refused as removed"
                );
                break;
            }
        }
    }
    for (line, _) in &mut lines {
        ended_without_revocation(&mut line.ws).await?;
    }
    for ws in &mut late {
        ended_without_revocation(ws).await?;
    }
    drop(local);
    drop(home);
    let (_home, _) = support::coordinator(&state, folder.path(), &flags);
    let (mut line, welcome) = join(&phone, address, &pin).await?;
    assert!(
        welcome["orbistPairingId"].as_str() == Some(pairing.as_str()),
        "the pairing id changed across an orderly restart"
    );
    assert_eq!(
        line.read("inf:tasks:board", json!([])).await?["tasks"],
        json!([])
    );
    let mut local = support::Client::connect(&state);
    let device = orbist_mobile::tls::pin(&phone.certificate)?;
    assert_eq!(
        local.call(&LocalRequest::RemovePhone { device }),
        LocalReply::Done
    );
    let error = phone.connect(address, &pin).await.unwrap_err();
    assert!(
        matches!(error.downcast_ref::<Error>(), Some(Error::Http(reply)) if reply.status() == 401)
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let frame = line.ws.next().await.context("missing removal notice")??;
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
