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
