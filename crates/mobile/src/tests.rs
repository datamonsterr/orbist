use super::*;
use futures_util::{SinkExt, StreamExt};
use rcgen::CertificateParams;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
};
use tokio_rustls::{
    TlsConnector,
    client::TlsStream,
    rustls::{ClientConfig, RootCertStore, pki_types::PrivatePkcs8KeyDer},
};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Error, Message},
};

type Socket = WebSocketStream<TlsStream<TcpStream>>;

async fn connect(host: &Host, key: Option<&KeyPair>) -> Result<TlsStream<TcpStream>> {
    let mut roots = RootCertStore::empty();
    let server = KeyPair::from_pem(&host.lock()?.data.key)?;
    roots.add(
        CertificateParams::new(vec!["localhost".into()])?
            .self_signed(&server)?
            .der()
            .clone(),
    )?;
    let builder = ClientConfig::builder_with_provider(Arc::new(tls::provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots);
    let cfg = if let Some(key) = key {
        let cert = CertificateParams::new(vec!["phone".into()])?.self_signed(key)?;
        builder.with_client_auth_cert(
            vec![cert.der().clone()],
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )?
    } else {
        builder.with_no_client_auth()
    };
    let stream = TlsConnector::from(Arc::new(cfg))
        .connect(
            "localhost".try_into()?,
            TcpStream::connect(host.addr).await?,
        )
        .await?;
    let cert = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|c| c.first())
        .context("missing cert")?;
    assert_eq!(tls::pin(cert)?, host.pin);
    Ok(stream)
}

async fn request(host: &Host, key: Option<&KeyPair>, route: &str, body: Value) -> Result<String> {
    request_on(connect(host, key).await?, route, body).await
}

async fn request_on(mut stream: TlsStream<TcpStream>, route: &str, body: Value) -> Result<String> {
    let req = format!(
        "{route} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.to_string().len()
    );
    stream.write_all(req.as_bytes()).await?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).await?;
    Ok(reply)
}

async fn upgrade(host: &Host, key: &KeyPair) -> Result<Socket> {
    let (ws, _) = client_async(
        format!("wss://{}/connection", host.addr),
        connect(host, Some(key)).await?,
    )
    .await?;
    Ok(ws)
}

async fn refused(host: &Host, key: &KeyPair) -> Result<()> {
    let Err(error) = upgrade(host, key).await else {
        anyhow::bail!("unexpected upgrade");
    };
    ensure!(
        matches!(error.downcast_ref::<Error>(), Some(Error::Http(reply)) if reply.status() == 401),
        "expected HTTP 401, got {error}"
    );
    Ok(())
}

async fn hello(ws: &mut Socket, system: &str) -> Result<()> {
    ws.send(Message::text(
        json!({"t":"hello","as":"view","system":system,"protocolVersion":"16.0.0"}).to_string(),
    ))
    .await?;
    Ok(())
}

async fn expect_close(ws: &mut Socket, code: u16) -> Result<()> {
    let frame = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await?
        .context("missing close")??;
    assert!(matches!(frame, Message::Close(Some(c)) if u16::from(c.code) == code));
    Ok(())
}

async fn socket(host: &Host, key: &KeyPair, system: &str) -> Result<Socket> {
    let mut ws = upgrade(host, key).await?;
    hello(&mut ws, system).await?;
    assert_eq!(receive(&mut ws).await?["t"], "welcome");
    Ok(ws)
}

async fn receive(ws: &mut Socket) -> Result<Value> {
    let msg = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await?
        .context("closed")??;
    Ok(serde_json::from_str(msg.to_text()?)?)
}

#[tokio::test]
async fn ios_pair_reuses_preflight_connection() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, listener) = Host::bind(&dir.path().join("host"), "127.0.0.1:0".parse()?).await?;
    let task = tokio::spawn(host.clone().serve(listener));
    let phone = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let link = host.invite()?;
    let (_, code) = link.split_once("&code=").context("code")?;
    let mut stream = BufReader::new(connect(&host, Some(&phone)).await?);
    stream
        .write_all(b"GET /connection HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await?;
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        ensure!(stream.read_line(&mut headers).await? > 0, "missing headers");
    }
    assert!(headers.starts_with("HTTP/1.1 426"));
    assert!(!headers.to_ascii_lowercase().contains("connection: close"));
    let body = json!({"code":code,"system":"ios","name":"iPhone","kind":"view"});
    let reply = request_on(stream.into_inner(), "POST /pair", body).await?;
    assert!(reply.starts_with("HTTP/1.1 201"));
    let (_, data) = reply.split_once("\r\n\r\n").context("missing body")?;
    assert_eq!(
        serde_json::from_str::<Value>(data)?,
        json!({"kind":"view","deviceId":host.pin})
    );
    task.abort();
    Ok(())
}

#[tokio::test]
async fn native_roundtrip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let state = dir.path().join("host");
    let (host, listener) = Host::bind(&state, "127.0.0.1:0".parse()?).await?;
    let task = tokio::spawn(host.clone().serve(listener));
    let phone = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let stranger = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let link = host.invite()?;
    let (_, code) = link.split_once("&code=").context("code")?;
    let pair = json!({"code":code,"system":"android","name":"Pixel","kind":"view"});
    assert!(
        request(&host, None, "POST /pair", pair.clone())
            .await
            .is_err()
    );
    assert!(
        request(&host, Some(&phone), "GET /connection", Value::Null)
            .await?
            .starts_with("HTTP/1.1 426")
    );
    assert!(
        request(&host, Some(&phone), "POST /pair", pair.clone())
            .await?
            .starts_with("HTTP/1.1 201")
    );
    let replay = request(&host, Some(&stranger), "POST /pair", pair).await?;
    assert!(replay.starts_with("HTTP/1.1 410 "));
    let (_, data) = replay.split_once("\r\n\r\n").context("missing body")?;
    assert_eq!(
        serde_json::from_str::<Value>(data)?,
        json!({"refused":"used"})
    );
    refused(&host, &stranger).await?;
    let mut mismatch = upgrade(&host, &phone).await?;
    hello(&mut mismatch, "ios").await?;
    expect_close(&mut mismatch, 1008).await?;
    let mut ws = socket(&host, &phone, "android").await?;
    let mut second = socket(&host, &phone, "android").await?;
    ws.send(Message::text(
        json!({"t":"invoke","channel":"inf:converse","id":1,"args":[{"text":"Hello","images":[]}]})
            .to_string(),
    ))
    .await?;
    assert_eq!(receive(&mut ws).await?["ok"], true);
    assert_eq!(receive(&mut ws).await?["payload"]["type"], "user_turn");
    assert_eq!(receive(&mut second).await?["payload"]["type"], "user_turn");
    host.command("reply Hi")?;
    assert_eq!(
        receive(&mut ws).await?["payload"]["type"],
        "firstmate_reply"
    );
    ws.send(Message::text(
        json!({"t":"invoke","channel":"inf:conversation:thread","id":4,"args":[{"limit":20}]})
            .to_string(),
    ))
    .await?;
    assert_eq!(
        receive(&mut ws).await?["value"]["rounds"][0]["reply"]["text"],
        "Hi"
    );
    let id = host.command("note Check this")?["cardId"].clone();
    assert_eq!(receive(&mut ws).await?["payload"][0]["id"], id);
    let args = json!([id,{"text":"","answers":[],"notes":[{"start":0,"kind":"paragraph","comment":"fix"}]},{"id":"sub","reading":"none"},false]);
    for i in 2..=3 {
        ws.send(Message::text(
            json!({"t":"invoke","channel":"inf:cards:reply","id":i,"args":args}).to_string(),
        ))
        .await?;
        assert_eq!(receive(&mut ws).await?["ok"], true);
        if i == 2 {
            assert_eq!(
                receive(&mut ws).await?["payload"]["messages"][0]["notes"][0]["comment"],
                "fix"
            );
        }
    }
    ws.send(Message::text(json!({"t":"invoke","channel":"inf:cards:note-done","id":5,"args":[id,{"id":"done","reading":"none"},{"answers":[{"written":"Looks good"}]}]}).to_string())).await?;
    assert_eq!(receive(&mut ws).await?["ok"], true);
    assert_eq!(receive(&mut ws).await?["payload"], json!([]));
    let device = host.command("list")?[0]["id"]
        .as_str()
        .context("id")?
        .to_string();
    let mut pending = upgrade(&host, &phone).await?;
    host.command(&format!("remove {device}"))?;
    hello(&mut pending, "android").await?;
    expect_close(&mut pending, 4401).await?;
    expect_close(&mut ws, 4401).await?;
    refused(&host, &phone).await?;
    task.abort();
    Ok(())
}

#[tokio::test]
async fn restart_and_refusals() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("host");
    let addr = "127.0.0.1:0".parse()?;
    assert!(Host::bind(&dir, "0.0.0.0:0".parse()?).await.is_err());
    let (host, _) = Host::bind(&dir, addr).await?;
    assert!(Host::bind(&dir, addr).await.is_err());
    let pin = host.pin.clone();
    assert!(
        KeyPair::from_pem(&host.lock()?.data.key)?.is_compatible(&rcgen::PKCS_ECDSA_P256_SHA256)
    );
    let link = host.invite()?;
    let (_, code) = link.split_once("&code=").context("code")?;
    let mut pair = json!({"code":code,"kind":"work","system":"ios","name":"Phone"});
    assert_eq!(host.pair("key".into(), &pair).0, 400);
    pair["kind"] = json!("view");
    host.lock()?.invite.as_mut().context("invite")?.1 = Instant::now();
    let (status, body) = host.pair("key".into(), &pair);
    assert_eq!(status, 410);
    assert_eq!(body.0, json!({"refused":"expired"}));
    pair["code"] = json!(token()?);
    let (status, body) = host.pair("key".into(), &pair);
    assert_eq!(status, 401);
    assert_eq!(body.0, json!({"refused":"unknown"}));
    pair["code"] = json!(host.invite()?.split_once("&code=").context("code")?.1);
    assert_eq!(host.pair("key".into(), &pair).0, 201);
    let next = host.invite()?;
    let (status, body) = host.pair("key".into(), &pair);
    assert_eq!(status, 410);
    assert_eq!(body.0, json!({"refused":"used"}));
    host.lock()?.used_invite.as_mut().context("used")?.1 = Instant::now();
    assert_eq!(host.pair("key".into(), &pair).0, 401);
    pair["code"] = json!(next.split_once("&code=").context("code")?.1);
    assert_eq!(host.pair("key".into(), &pair).0, 409);
    let id = host.command("question Ship?")?["cardId"].clone();
    {
        let mut guard = host.lock()?;
        assert!(
            guard
                .invoke("key", &pin, "inf:cards:act", &[id.clone(), json!("other")])
                .is_err()
        );
        guard.invoke("key", &pin, "inf:cards:act", &[id, json!("yes")])?;
    }
    drop(host);
    let (again, _) = Host::bind(&dir, addr).await?;
    assert_eq!(again.pin, pin);
    assert_eq!(again.command("list")?[0]["name"], "Phone");
    assert_eq!(again.command("history")?[1]["args"][1], "yes");
    assert_eq!(
        fs::metadata(dir.join("state.json"))?.permissions().mode() & 0o777,
        0o600
    );
    Ok(())
}

#[tokio::test]
async fn one_invitation_race_then_offline_removal() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("host");
    let addr = "127.0.0.1:0".parse()?;
    let phones = [
        KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?,
        KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?,
    ];
    let (host, listener) = Host::bind(&dir, addr).await?;
    let task = tokio::spawn(host.clone().serve(listener));
    let link = host.invite()?;
    let code = link.split_once("&code=").context("code")?.1;
    let pair = |system| json!({"code":code,"kind":"view","system":system,"name":"Phone"});
    let (ios, android) = tokio::try_join!(
        request(&host, Some(&phones[0]), "POST /pair", pair("ios")),
        request(&host, Some(&phones[1]), "POST /pair", pair("android"))
    )?;
    let (winner, system, loser) = if ios.starts_with("HTTP/1.1 201 ") {
        (0, "ios", android)
    } else {
        assert!(android.starts_with("HTTP/1.1 201 "));
        (1, "android", ios)
    };
    assert!(loser.starts_with("HTTP/1.1 410 "));
    refused(&host, &phones[1 - winner]).await?;
    socket(&host, &phones[winner], system)
        .await?
        .close(None)
        .await?;
    let devices = host.command("list")?;
    assert_eq!(devices.as_array().context("phones")?.len(), 1);
    let id = devices[0]["id"].as_str().context("id")?;
    host.command("question Continue?")?;
    host.command(&format!("remove {id}"))?;
    let history = host.command("history")?;
    task.abort();
    drop(task.await);
    tokio::time::timeout(Duration::from_secs(3), async {
        while Arc::strong_count(&host.inner) > 1 {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    drop(host);
    let (again, listener) = Host::bind(&dir, addr).await?;
    let task = tokio::spawn(again.clone().serve(listener));
    for key in &phones {
        refused(&again, key).await?;
    }
    assert_eq!(again.command("list")?, json!([]));
    assert_eq!(again.command("history")?, history);
    task.abort();
    Ok(())
}

#[test]
fn offline_revoke_fences_existing_companion_and_preserves_history() -> Result<()> {
    use crate::outbox::{Action, Grants, Outbox};
    let dir = tempfile::tempdir()?;
    let queue = tempfile::tempdir()?;
    let old = json!({
        "key": "existing",
        "board": {"history":[{"text":"prior"}],"cards":[],"threads":{},"turn":null,"submissions":{}},
        "phones": {
            "a": {"id":"captain","name":"one","system":"ios"},
            "b": {"id":"lost","name":"two","system":"android"}
        }
    });
    let mut inner = Inner {
        dir: dir.path().into(),
        directory: File::open(dir.path())?,
        invite: None,
        used_invite: None,
        data: serde_json::from_value(old)?,
        seq: 0,
        changes: broadcast::channel(32).0,
        events: broadcast::channel(64).0,
    };
    let mut phone = Outbox::open(queue.path(), "work", "captain", &[4; 32])?;
    phone.queue("remove", Action::Revoke("lost".into()))?;
    phone.queue("ask", Action::Ask("next".into()))?;
    inner.update_offline("work", |home| {
        home.set_grants(
            "captain",
            Grants {
                manage_devices: true,
                ..Grants::default()
            },
        )
    })?;
    inner.replay("work", &mut [&mut phone], 1, 10)?;
    inner.replay("work", &mut [&mut phone], 1, 11)?;
    let saved: Data = serde_json::from_slice(&fs::read(dir.path().join("state.json"))?)?;
    assert_eq!(saved.key, "existing");
    assert!(!saved.phones.contains_key("b"));
    assert_eq!(saved.board.history.len(), 2);
    assert_eq!(saved.board.history[0]["text"], "prior");
    assert_eq!(saved.board.history[1]["args"][0]["text"], "next");
    inner.revoke("captain")?;
    inner.update_offline("work", |home| {
        assert!(home.set_grants("captain", Grants::default()).is_err());
        Ok(())
    })
}
struct Heard {
    frame: Value,
    text: String,
    pieces: Vec<String>,
}

async fn text_message(ws: &mut Socket) -> Result<String> {
    orbist_trace::skip!("Test helper for frame-parts transport tests");
    let msg = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await?
        .context("closed")??;
    ensure!(msg.is_text(), "expected a text message, got {msg:?}");
    Ok(msg.to_text()?.to_owned())
}

async fn heard(ws: &mut Socket) -> Result<Heard> {
    orbist_trace::skip!("Test helper for frame-parts transport tests");
    let first = text_message(ws).await?;
    let header: Value = serde_json::from_str(&first)?;
    if header["t"] != "parts" {
        return Ok(Heard {
            frame: header,
            text: first,
            pieces: Vec::new(),
        });
    }
    ensure!(first.len() <= 64, "parts header of {} bytes", first.len());
    let bytes = header["bytes"].as_u64().context("parts without bytes")?;
    ensure!(
        bytes > 0 && header == json!({"t":"parts","bytes":bytes}),
        "invalid parts header {header}"
    );
    let mut pieces = Vec::new();
    let mut have = 0;
    while have < bytes {
        let piece = text_message(ws).await?;
        ensure!(
            !piece.is_empty() && piece.len() <= 65_536,
            "piece of {} bytes",
            piece.len()
        );
        have += u64::try_from(piece.len())?;
        pieces.push(piece);
    }
    ensure!(have == bytes, "parts ran to {have} of {bytes} bytes");
    let text = pieces.concat();
    Ok(Heard {
        frame: serde_json::from_str(&text)?,
        text,
        pieces,
    })
}

fn utf8_text(seed: usize, bytes: usize) -> String {
    orbist_trace::skip!("Test helper for frame-parts transport tests");
    let mut text = format!("{seed:03}·");
    for c in "é😀漢字ßЖ".chars().cycle() {
        if text.len() + c.len_utf8() > bytes {
            break;
        }
        text.push(c);
    }
    text
}

async fn paired(host: &Host) -> Result<KeyPair> {
    orbist_trace::skip!("Test helper for frame-parts transport tests");
    let phone = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let link = host.invite()?;
    let (_, code) = link.split_once("&code=").context("code")?;
    let pair = json!({"code":code,"system":"android","name":"Pixel","kind":"view"});
    ensure!(
        request(host, Some(&phone), "POST /pair", pair)
            .await?
            .starts_with("HTTP/1.1 201"),
        "pairing refused"
    );
    Ok(phone)
}

async fn seed_exchanges(host: &Host, phone: &KeyPair) -> Result<Vec<(String, String)>> {
    orbist_trace::skip!("Test helper for frame-parts transport tests");
    let mut ws = socket(host, phone, "android").await?;
    let mut seeded = Vec::new();
    for i in 0..20 {
        let you = utf8_text(i, 16_000);
        let reply = utf8_text(i, 8_000);
        ws.send(Message::text(
            json!({"t":"invoke","channel":"inf:converse","id":i,"args":[{"text":you,"images":[]}]})
                .to_string(),
        ))
        .await?;
        assert_eq!(receive(&mut ws).await?["ok"], true);
        assert_eq!(receive(&mut ws).await?["payload"]["type"], "user_turn");
        host.command(&format!("reply {reply}"))?;
        assert_eq!(
            receive(&mut ws).await?["payload"]["type"],
            "firstmate_reply"
        );
        seeded.push((you, reply));
    }
    Ok(seeded)
}

async fn socket_with(host: &Host, key: &KeyPair, changes: &Value) -> Result<Socket> {
    orbist_trace::skip!("Test helper for frame-parts transport tests");
    let mut ws = upgrade(host, key).await?;
    ws.send(Message::text(
        json!({"t":"hello","as":"view","system":"android","protocolVersion":"16.0.0","changes":changes})
            .to_string(),
    ))
    .await?;
    let welcome = heard(&mut ws).await?;
    assert_eq!(welcome.pieces, Vec::<String>::new());
    assert_eq!(welcome.frame["t"], "welcome");
    Ok(ws)
}

async fn call(ws: &mut Socket, id: u64, channel: &str, args: &Value) -> Result<()> {
    orbist_trace::skip!("Test helper for frame-parts transport tests");
    ws.send(Message::text(
        json!({"t":"invoke","channel":channel,"id":id,"args":args}).to_string(),
    ))
    .await?;
    Ok(())
}

async fn quiet_after(ws: &mut Socket, id: u64) -> Result<()> {
    orbist_trace::skip!("Test helper for frame-parts transport tests");
    call(ws, id, "inf:conversation:state", &json!([])).await?;
    let next = heard(ws).await?;
    assert_eq!(next.pieces, Vec::<String>::new());
    assert!(next.text.len() <= 1_024);
    assert_eq!(
        next.frame,
        json!({"t":"result","id":id,"ok":true,"value":{"busy":false}})
    );
    Ok(())
}

#[tokio::test]
async fn frame_parts_split_long_history_only_for_phones_that_ask() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, listener) = Host::bind(&dir.path().join("host"), "127.0.0.1:0".parse()?).await?;
    let task = tokio::spawn(host.clone().serve(listener));
    let phone = paired(&host).await?;
    let seeded = seed_exchanges(&host, &phone).await?;
    let mut parts = socket_with(&host, &phone, &json!(["frame-parts"])).await?;
    let mut plain = socket(&host, &phone, "android").await?;
    let mut unknown =
        socket_with(&host, &phone, &json!(["future-change", "frame-parts-v2"])).await?;
    for ws in [&mut parts, &mut plain, &mut unknown] {
        call(ws, 7, "inf:conversation:thread", &json!([{"limit":20}])).await?;
    }
    let split = heard(&mut parts).await?;
    let whole = heard(&mut plain).await?;
    let other = heard(&mut unknown).await?;
    assert_eq!(whole.pieces, Vec::<String>::new());
    assert_eq!(other.pieces, Vec::<String>::new());
    assert!(whole.text.len() > 65_536);
    assert_eq!(other.text, whole.text);
    assert!(split.pieces.len() >= 2);
    assert_eq!(split.text.len(), whole.text.len());
    assert_eq!(split.frame, whole.frame);
    assert_eq!(split.frame["id"], 7);
    assert_eq!(split.frame["ok"], true);
    assert_eq!(split.frame["value"]["more"], false);
    let rounds = split.frame["value"]["rounds"]
        .as_array()
        .context("rounds")?;
    assert_eq!(rounds.len(), seeded.len());
    for (round, (you, reply)) in rounds.iter().zip(seeded.iter().rev()) {
        assert_eq!(round["you"], you.as_str());
        assert_eq!(round["reply"]["text"], reply.as_str());
    }
    let ids = rounds
        .iter()
        .filter_map(|round| round["id"].as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), seeded.len());
    for (ws, id) in [(&mut parts, 8), (&mut plain, 9), (&mut unknown, 10)] {
        quiet_after(ws, id).await?;
    }
    task.abort();
    Ok(())
}

#[tokio::test]
async fn frame_parts_keep_pushes_whole_and_in_sequence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, listener) = Host::bind(&dir.path().join("host"), "127.0.0.1:0".parse()?).await?;
    let task = tokio::spawn(host.clone().serve(listener));
    let phone = paired(&host).await?;
    seed_exchanges(&host, &phone).await?;
    let mut parts = socket_with(&host, &phone, &json!(["frame-parts"])).await?;
    let mut plain = socket(&host, &phone, "android").await?;
    let mut seq = None;
    let mut parted = 0;
    for n in 0..10 {
        let text = if n == 0 {
            "ok".to_string()
        } else {
            utf8_text(100 + n, 8_000)
        };
        host.command(&format!("note {text}"))?;
        let split = heard(&mut parts).await?;
        let whole = heard(&mut plain).await?;
        assert_eq!(whole.pieces, Vec::<String>::new());
        assert_eq!(split.frame, whole.frame);
        assert_eq!(split.frame["t"], "push");
        assert_eq!(split.frame["channel"], "inf:cards");
        assert_eq!(split.frame["payload"].as_array().map(Vec::len), Some(n + 1));
        assert_eq!(split.frame["payload"][0]["body"], format!("<p>{text}</p>"));
        if let Some(previous) = seq {
            assert_eq!(split.frame["seq"], json!(previous + 1));
        }
        seq = split.frame["seq"].as_u64();
        if whole.text.len() <= 1_024 {
            assert_eq!(split.pieces, Vec::<String>::new());
        }
        if whole.text.len() > 65_536 {
            assert!(split.pieces.len() >= 2);
            parted += 1;
        }
    }
    assert!(parted > 0);
    call(
        &mut parts,
        30,
        "inf:conversation:thread",
        &json!([{"limit":20}]),
    )
    .await?;
    let last = utf8_text(200, 8_000);
    host.command(&format!("note {last}"))?;
    let first = heard(&mut parts).await?;
    let second = heard(&mut parts).await?;
    let (result, push) = if first.frame["t"] == "result" {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(result.frame["id"], 30);
    assert_eq!(
        result.frame["value"]["rounds"].as_array().map(Vec::len),
        Some(20)
    );
    assert!(result.pieces.len() >= 2);
    assert_eq!(push.frame["t"], "push");
    assert_eq!(push.frame["seq"], json!(seq.context("seq")? + 1));
    assert_eq!(push.frame["payload"][0]["body"], format!("<p>{last}</p>"));
    assert!(push.pieces.len() >= 2);
    let whole = heard(&mut plain).await?;
    assert_eq!(whole.pieces, Vec::<String>::new());
    assert_eq!(whole.frame, push.frame);
    quiet_after(&mut parts, 31).await?;
    quiet_after(&mut plain, 32).await?;
    task.abort();
    Ok(())
}

#[tokio::test]
async fn frame_parts_oversized_logical_frame_fails_closed() -> Result<()> {
    #[derive(Clone)]
    struct OversizedBackend {
        host_pin: String,
    }

    impl crate::Backend for OversizedBackend {
        type Changes = tokio::sync::broadcast::Receiver<Value>;

        fn host_pin(&self) -> &str {
            &self.host_pin
        }

        fn pair(&self, _: String, _: Value) -> impl Future<Output = (u16, Value)> {
            ready((404, Value::Null))
        }

        fn authorize(&mut self, _: &str) -> impl Future<Output = Result<Option<String>>> {
            ready(Ok(Some("android".to_owned())))
        }

        fn subscribe(&self) -> Result<(Self::Changes, u64)> {
            let (tx, rx) = tokio::sync::broadcast::channel(4);
            drop(tx);
            Ok((rx, 0))
        }

        fn invoke(
            &self,
            _: String,
            _: u64,
            _: String,
            _: Vec<Value>,
        ) -> impl Future<Output = Result<Value>> {
            ready(Ok(Value::String("a".repeat((64 << 20) + 1))))
        }

        fn leave(&self, _: String) -> impl Future<Output = Result<()>> {
            ready(Ok(()))
        }

        async fn change(&mut self, _: String, _: &mut Self::Changes) -> Result<Value> {
            std::future::pending().await
        }
    }

    let dir = tempfile::tempdir()?;
    let (host, _) = Host::bind(&dir.path().join("host"), "127.0.0.1:0".parse()?).await?;
    let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let acceptor = host.tls.clone();
    let backend = OversizedBackend {
        host_pin: host.pin.clone(),
    };
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        crate::serve_connection(stream, acceptor, backend).await;
    });

    let mut roots = RootCertStore::empty();
    let server_key = KeyPair::from_pem(&host.lock()?.data.key)?;
    roots.add(
        CertificateParams::new(vec!["localhost".into()])?
            .self_signed(&server_key)?
            .der()
            .clone(),
    )?;
    let cert = CertificateParams::new(vec!["phone".into()])?.self_signed(&key)?;
    let client_cfg = ClientConfig::builder_with_provider(Arc::new(tls::provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_client_auth_cert(
            vec![cert.der().clone()],
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )?;
    let tcp = TcpStream::connect(addr).await?;
    let tls_stream = TlsConnector::from(Arc::new(client_cfg))
        .connect("localhost".try_into()?, tcp)
        .await?;
    let (mut ws, _) = client_async("wss://localhost/connection", tls_stream).await?;
    ws.send(Message::text(
        json!({"t":"hello","as":"view","system":"android","protocolVersion":"16.0.0","changes":["frame-parts"]})
            .to_string(),
    ))
    .await?;
    let welcome = heard(&mut ws).await?;
    assert_eq!(welcome.frame["t"], "welcome");
    call(&mut ws, 99, "inf:conversation:thread", &json!([])).await?;
    let next = tokio::time::timeout(Duration::from_secs(5), ws.next()).await?;
    match next {
        None | Some(Err(_) | Ok(Message::Close(_))) => {}
        Some(Ok(msg)) => anyhow::bail!("expected closed socket on >64MiB frame, got {msg:?}"),
    }
    server.abort();
    Ok(())
}
