#![cfg(unix)]

use anyhow::{Context, Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use orbist_mobile::{
    Host,
    outbox::{Action, Grants, Outbox, Refusal, Status},
    tls,
};
use rcgen::{CertificateParams, KeyPair};
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines},
    net::TcpStream,
    process::{Child, ChildStdin, ChildStdout, Command},
};
use tokio_rustls::{
    TlsConnector,
    client::TlsStream,
    rustls::{
        self, ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    },
};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Error as WsError, Message},
};

type Socket = WebSocketStream<TlsStream<TcpStream>>;

const PATIENCE: Duration = Duration::from_secs(120);

#[derive(Debug)]
struct Pinned(String);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        if tls::pin(leaf)? == self.0 {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(TlsError::General("unexpected computer".into()))
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Err(TlsError::General("TLS 1.3 required".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            signature,
            &tls::provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

struct Invitation {
    at: String,
    pin: String,
    code: String,
}

impl Invitation {
    fn read(path: &Path) -> Result<Self> {
        let link = std::fs::read_to_string(path)?;
        let query = link
            .strip_prefix("orbist://join?")
            .context("not a join link")?;
        let field = |name: &str| {
            query
                .split('&')
                .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
                .map(str::to_owned)
                .with_context(|| format!("missing {name}"))
        };
        Ok(Self {
            at: field("at")?,
            pin: field("key")?,
            code: field("code")?,
        })
    }
}

struct Phone {
    key: KeyPair,
    at: String,
    pin: String,
}

impl Phone {
    fn new(invitation: &Invitation) -> Result<Self> {
        Ok(Self {
            key: KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?,
            at: invitation.at.clone(),
            pin: invitation.pin.clone(),
        })
    }

    async fn connect(&self) -> Result<TlsStream<TcpStream>> {
        let cert = CertificateParams::new(vec!["phone".into()])?.self_signed(&self.key)?;
        let config = ClientConfig::builder_with_provider(Arc::new(tls::provider()))
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned(self.pin.clone())))
            .with_client_auth_cert(
                vec![cert.der().clone()],
                PrivatePkcs8KeyDer::from(self.key.serialize_der()).into(),
            )?;
        Ok(TlsConnector::from(Arc::new(config))
            .connect("localhost".try_into()?, TcpStream::connect(&self.at).await?)
            .await?)
    }

    async fn pair(&self, code: &str, name: &str) -> Result<(u16, Value)> {
        let body = json!({"code":code,"system":"android","name":name,"kind":"view"}).to_string();
        let mut stream = self.connect().await?;
        stream
            .write_all(
                format!(
                    "POST /pair HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await?;
        let (head, data) = reply.split_once("\r\n\r\n").context("no body")?;
        let status = head
            .split_whitespace()
            .nth(1)
            .context("no status")?
            .parse()?;
        Ok((status, serde_json::from_str(data)?))
    }

    async fn socket(&self) -> Result<Socket> {
        let (mut ws, _) = client_async(
            format!("wss://{}/connection", self.at),
            self.connect().await?,
        )
        .await?;
        ws.send(Message::text(
            json!({"t":"hello","as":"view","system":"android","protocolVersion":"16.0.0"})
                .to_string(),
        ))
        .await?;
        ensure!(receive(&mut ws).await?["t"] == "welcome", "not welcomed");
        Ok(ws)
    }

    async fn refused(&self) -> Result<()> {
        match client_async(
            format!("wss://{}/connection", self.at),
            self.connect().await?,
        )
        .await
        {
            Err(WsError::Http(reply)) if reply.status() == 401 => Ok(()),
            Err(error) => bail!("expected HTTP 401, got {error}"),
            Ok(_) => bail!("a revoked phone opened a connection"),
        }
    }
}

async fn receive(ws: &mut Socket) -> Result<Value> {
    let message = tokio::time::timeout(PATIENCE, ws.next())
        .await?
        .context("closed")??;
    Ok(serde_json::from_str(message.to_text()?)?)
}

async fn pushed(ws: &mut Socket, kind: &str) -> Result<()> {
    tokio::time::timeout(PATIENCE, async {
        loop {
            if receive(ws).await?["payload"]["type"] == kind {
                return Ok(());
            }
        }
    })
    .await?
}

async fn say(ws: &mut Socket, id: u64, text: &str) -> Result<()> {
    ws.send(Message::text(
        json!({"t":"invoke","channel":"inf:converse","id":id,"args":[{"text":text,"images":[]}]})
            .to_string(),
    ))
    .await?;
    tokio::time::timeout(PATIENCE, async {
        loop {
            let reply = receive(ws).await?;
            if reply["id"] == id {
                ensure!(reply["ok"] == true, "message refused: {reply}");
                return Ok(());
            }
        }
    })
    .await?
}

async fn thread(ws: &mut Socket, id: u64) -> Result<Value> {
    ws.send(Message::text(
        json!({"t":"invoke","channel":"inf:conversation:thread","id":id,"args":[{"limit":20}]})
            .to_string(),
    ))
    .await?;
    tokio::time::timeout(PATIENCE, async {
        loop {
            let reply = receive(ws).await?;
            if reply["id"] == id {
                return Ok(reply["value"]["rounds"].clone());
            }
        }
    })
    .await?
}

struct Companion {
    child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
}

impl Companion {
    async fn start(state: &Path, link: Option<&Path>) -> Result<(Self, String)> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_orbist-mobile"));
        command
            .args(["--bind", "127.0.0.1:0", "--state"])
            .arg(state)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(link) = link {
            command.arg("--link-file").arg(link);
        }
        let mut child = command.spawn()?;
        let stdin = child.stdin.take().context("stdin")?;
        let mut lines = BufReader::new(child.stdout.take().context("stdout")?).lines();
        let first = tokio::time::timeout(PATIENCE, lines.next_line())
            .await??
            .context("the companion exited")?;
        let addr = first
            .strip_prefix("listening ")
            .context("no listening address")?
            .to_owned();
        Ok((
            Self {
                child,
                stdin,
                lines,
            },
            addr,
        ))
    }

    async fn output(&mut self, matches: impl Fn(&Value) -> bool) -> Result<Value> {
        tokio::time::timeout(PATIENCE, async {
            while let Some(line) = self.lines.next_line().await? {
                if let Ok(value) = serde_json::from_str::<Value>(&line)
                    && matches(&value)
                {
                    return Ok(value);
                }
            }
            bail!("the companion exited")
        })
        .await?
    }

    async fn run(&mut self, line: &str, matches: impl Fn(&Value) -> bool) -> Result<Value> {
        self.stdin.write_all(format!("{line}\n").as_bytes()).await?;
        self.output(matches).await
    }

    async fn phone_id(&mut self, name: &str) -> Result<String> {
        let phones = self.run("list", Value::is_array).await?;
        phones
            .as_array()
            .into_iter()
            .flatten()
            .find(|phone| phone["name"] == name)
            .and_then(|phone| phone["id"].as_str())
            .map(str::to_owned)
            .with_context(|| format!("{name} is not paired"))
    }

    async fn quit(mut self) -> Result<()> {
        self.stdin.write_all(b"quit\n").await?;
        let status = tokio::time::timeout(PATIENCE, self.child.wait()).await??;
        ensure!(status.success(), "the companion failed: {status}");
        Ok(())
    }
}

async fn revoke_offline(state: &Path, pin: &str, captain_id: &str, lost_id: &str) -> Result<()> {
    let (home, _) = Host::bind(state, "127.0.0.1:0".parse()?).await?;
    home.update_offline(|authority| {
        authority.set_grants(
            captain_id,
            Grants {
                manage_devices: true,
                ..Grants::default()
            },
        )
    })?;
    let queues = tempfile::tempdir()?;
    std::fs::create_dir_all(queues.path().join("lost"))?;
    std::fs::create_dir_all(queues.path().join("captain"))?;
    let mut lost_queue = Outbox::open(&queues.path().join("lost"), pin, lost_id, &[2; 32])?;
    let mut captain_queue =
        Outbox::open(&queues.path().join("captain"), pin, captain_id, &[1; 32])?;
    lost_queue.queue("early", Action::NotifyOnReturn("desk".into()))?;
    home.replay(&mut [&mut lost_queue], 1, 9)?;
    assert_eq!(lost_queue.status("early"), Some(Status::Applied));
    lost_queue.queue("stale", Action::Ask("Written by the lost phone".into()))?;
    lost_queue.queue("takeover", Action::Revoke(captain_id.to_owned()))?;
    captain_queue.queue("notice", Action::NotifyOnReturn("desk".into()))?;
    captain_queue.queue("remove", Action::Revoke(lost_id.to_owned()))?;
    captain_queue.queue("asked", Action::Ask("Written by the captain".into()))?;
    home.replay(&mut [&mut lost_queue, &mut captain_queue], 1, 10)?;
    home.replay(&mut [&mut lost_queue, &mut captain_queue], 1, 11)?;
    assert_eq!(captain_queue.status("remove"), Some(Status::Applied));
    assert_eq!(
        lost_queue.status("stale"),
        Some(Status::Refused(Refusal::Unauthorized))
    );
    assert_eq!(
        lost_queue.status("takeover"),
        Some(Status::Refused(Refusal::Unauthorized))
    );
    assert_eq!(
        home.update_offline(|authority| Ok(authority.return_alerts("desk")))?,
        [captain_id]
    );
    assert_eq!(
        home.update_offline(|authority| Ok(authority.return_alerts("desk")))?,
        Vec::<String>::new()
    );
    assert_eq!(captain_queue.status("asked"), Some(Status::Applied));
    let history = home.command("history")?.to_string();
    assert!(history.contains("Written by the captain"));
    assert!(!history.contains("Written by the lost phone"));
    Ok(())
}

#[tokio::test]
async fn phones_pair_from_link_files_talk_and_a_revoked_phone_stays_out() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let state = dir.path().join("state");
    let first_link = dir.path().join("first.link");
    let (mut desk, addr) = Companion::start(&state, Some(&first_link)).await?;
    let first = Invitation::read(&first_link)?;
    assert_eq!(first.at, addr);

    let mut captain = Phone::new(&first)?;
    let stranger = Phone::new(&first)?;
    assert_eq!(
        stranger.pair("not-the-code", "Stranger").await?,
        (401, json!({"refused":"unknown"}))
    );
    let (status, paired) = captain.pair(&first.code, "Captain").await?;
    assert_eq!(status, 201);
    assert_eq!(paired["deviceId"], first.pin);
    desk.output(|event| event["paired"].is_string() && event["name"] == "Captain")
        .await?;
    assert_eq!(
        stranger.pair(&first.code, "Stranger").await?,
        (410, json!({"refused":"used"}))
    );
    stranger.refused().await?;

    let mut on_captain = captain.socket().await?;
    say(&mut on_captain, 1, "Hello from the phone").await?;
    desk.run("reply Hello from the desk", |reply| {
        reply["command"] == "reply"
    })
    .await?;
    pushed(&mut on_captain, "firstmate_reply").await?;
    let rounds = thread(&mut on_captain, 2).await?;
    assert_eq!(rounds[0]["you"], "Hello from the phone");
    assert_eq!(rounds[0]["reply"]["text"], "Hello from the desk");
    let history = desk.run("history", Value::is_array).await?;
    assert!(history.to_string().contains("Hello from the phone"));
    drop(on_captain);
    desk.quit().await?;

    let second_link = dir.path().join("second.link");
    let (mut desk, _) = Companion::start(&state, Some(&second_link)).await?;
    let second = Invitation::read(&second_link)?;
    captain.at.clone_from(&second.at);
    assert_eq!(second.pin, first.pin, "the computer keeps its identity");
    assert_eq!(
        captain.pair(&first.code, "Captain").await?.0,
        401,
        "an earlier invitation is gone after a restart"
    );
    let mut lost = Phone::new(&second)?;
    assert_eq!(lost.pair(&second.code, "Lost").await?.0, 201);
    let captain_id = desk.phone_id("Captain").await?;
    let lost_id = desk.phone_id("Lost").await?;
    assert_ne!(captain_id, lost_id);
    let mut on_captain = captain.socket().await?;
    let mut on_lost = lost.socket().await?;
    say(&mut on_lost, 1, "Hello from the second phone").await?;
    pushed(&mut on_captain, "user_turn").await?;
    drop((on_captain, on_lost));
    desk.quit().await?;

    revoke_offline(&state, &first.pin, &captain_id, &lost_id).await?;

    let (mut desk, addr) = Companion::start(&state, None).await?;
    lost.at.clone_from(&addr);
    captain.at = addr;
    lost.refused().await?;
    let phones = desk.run("list", Value::is_array).await?;
    assert_eq!(phones.as_array().map(Vec::len), Some(1));
    assert_eq!(phones[0]["id"], captain_id.as_str());
    let mut on_captain = captain.socket().await?;
    say(&mut on_captain, 1, "Still here").await?;
    drop(on_captain);
    desk.quit().await?;

    let (home, _) = Host::bind(&state, "127.0.0.1:0".parse()?).await?;
    let queue = tempfile::tempdir()?;
    let mut returning = Outbox::open(queue.path(), &first.pin, &captain_id, &[3; 32])?;
    returning.queue("notice-again", Action::NotifyOnReturn("desk".into()))?;
    home.replay(&mut [&mut returning], 1, 20)?;
    assert_eq!(returning.status("notice-again"), Some(Status::Applied));
    home.command(&format!("remove {captain_id}"))?;
    assert_eq!(
        home.update_offline(|authority| Ok(authority.return_alerts("desk")))?,
        Vec::<String>::new(),
        "a removed phone gets no alert when the computer returns"
    );
    drop(home);

    let (desk, addr) = Companion::start(&state, None).await?;
    captain.at = addr;
    captain.refused().await?;
    desk.quit().await?;
    Ok(())
}
