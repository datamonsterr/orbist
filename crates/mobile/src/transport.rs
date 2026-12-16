use crate::tls;
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit,
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

const TIMEOUT: Duration = Duration::from_secs(10);

pub const VERSION: &str = "16.0.0";

pub struct Pair {
    pub name: String,
    pub system: String,
    pub code: String,
    pub again: bool,
}

impl Pair {
    #[must_use]
    pub fn parse(body: &Value) -> Option<Self> {
        let name = body["name"].as_str().unwrap_or("").trim();
        let system = body["system"].as_str().unwrap_or("");
        if body["kind"] != "view"
            || !matches!(system, "ios" | "android")
            || name.is_empty()
            || name.len() > 256
            || name.chars().any(char::is_control)
        {
            return None;
        }
        let code = body["code"].as_str().filter(|code| !code.is_empty())?;

        Some(Self {
            name: name.into(),
            system: system.into(),
            code: code.into(),
            again: body["again"] == true,
        })
    }
}

pub trait Backend: Clone + Send + Sync + 'static {
    type Changes: Send;
    const FEATURES: &[&str] = &["card-annotations", "removal-notice"];
    const LIMIT: usize = 65536;
    fn host_pin(&self) -> &str;
    fn pair(&self, pin: String, body: Value) -> impl Future<Output = (u16, Value)> + Send;
    fn authorize(&mut self, pin: &str) -> impl Future<Output = Option<String>> + Send;
    fn subscribe(&self) -> Result<(Self::Changes, u64)>;
    fn invoke(
        &self,
        pin: String,
        id: u64,
        channel: String,
        args: Vec<Value>,
    ) -> impl Future<Output = Result<Value>> + Send;
    fn leave(&self, pin: String) -> impl Future<Output = Result<()>> + Send;
    fn pairing_id(&self) -> Option<String> {
        orbist_trace::skip!("Legacy companion backends have no coordinator pairing id");
        None
    }
    fn change(
        &mut self,
        pin: String,
        changes: &mut Self::Changes,
    ) -> impl Future<Output = Result<Value>> + Send;
}

pub async fn serve_connection<B: Backend>(tcp: TcpStream, tls: TlsAcceptor, mut host: B) {
    let Ok(Ok(stream)) = timeout(TIMEOUT, tls.accept(tcp)).await else {
        return;
    };
    let Some(leaf) = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|c| c.first())
    else {
        return;
    };
    let Ok(pin) = tls::pin(leaf) else { return };
    let pair_host = host.clone();
    let pair_pin = pin.clone();

    let app = Router::new()
        .route(
            "/pair",
            post(move |Json(body): Json<Value>| async move {
                let (status, reply) = pair_host.pair(pair_pin, body).await;
                (
                    StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                    Json(reply),
                )
            }),
        )
        .route(
            "/connection",
            get(
                move |headers: HeaderMap,
                      upgrade: Result<
                    WebSocketUpgrade,
                    axum::extract::ws::rejection::WebSocketUpgradeRejection,
                >| async move {
                    if !headers.contains_key("upgrade") {
                        return StatusCode::UPGRADE_REQUIRED.into_response();
                    }
                    let Ok(ws) = upgrade else {
                        return StatusCode::BAD_REQUEST.into_response();
                    };

                    let Some(system) = host.authorize(&pin).await else {
                        return StatusCode::UNAUTHORIZED.into_response();
                    };
                    ws.max_message_size(B::LIMIT)
                        .max_frame_size(B::LIMIT)
                        .on_upgrade(move |socket| async move {
                            session(host, socket, pin, system).await.ok();
                        })
                },
            ),
        )
        .layer(DefaultBodyLimit::max(4096));
    timeout(
        TIMEOUT,
        hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
            .with_upgrades(),
    )
    .await
    .ok();
}

async fn session<B: Backend>(
    mut host: B,
    mut ws: WebSocket,
    pin: String,
    system: String,
) -> Result<()> {
    orbist_trace::skip!("Transport session delegates authorization and invocations to Backend");
    let Some(Ok(Message::Text(text))) = timeout(TIMEOUT, ws.recv()).await? else {
        return Ok(());
    };
    let hello: Value = serde_json::from_str(&text)?;
    if hello["t"] != "hello"
        || hello["as"] != "view"
        || hello["system"] != system
        || hello["protocolVersion"] != VERSION
    {
        return close(&mut ws, 1008, "invalid hello").await;
    }

    let (mut changes, seq) = host.subscribe()?;
    if host.authorize(&pin).await.as_ref() != Some(&system) {
        return close(&mut ws, 4401, "removed").await;
    }
    let mut welcome = json!({
        "t":"welcome", "epoch":host.host_pin(), "seq":seq, "catchUp":"reload",
        "access":"full", "protocolVersion":VERSION, "name":"Orbist",
        "changes":B::FEATURES
    });
    if let Some(pairing_id) = host.pairing_id() {
        welcome["orbistPairingId"] = json!(pairing_id);
    }
    send(&mut ws, welcome).await?;
    loop {
        let outgoing = tokio::select! {
            change = host.change(pin.clone(), &mut changes) => change,
            incoming = ws.recv() => match incoming.transpose()? {
                Some(Message::Text(text)) => {
                    let request: Value = serde_json::from_str(&text)?;
                    ensure!(shallow(&request, 16), "frame too deeply nested");

                    respond(&host, &pin, request).await
                }
                Some(Message::Ping(_) | Message::Pong(_)) => continue,
                _ => break,
            },
        };
        if host.authorize(&pin).await.as_ref() != Some(&system) {
            return close(&mut ws, 4401, "removed").await;
        }
        let outgoing = outgoing?;
        if !outgoing.is_null() {
            send(&mut ws, outgoing).await?;
        }
    }
    Ok(())
}

async fn close(ws: &mut WebSocket, code: u16, reason: &'static str) -> Result<()> {
    let frame = CloseFrame {
        code,
        reason: reason.into(),
    };
    timeout(TIMEOUT, ws.send(Message::Close(Some(frame)))).await??;
    Ok(())
}

async fn respond(host: &impl Backend, pin: &str, mut frame: Value) -> Result<Value> {
    match frame["t"].as_str() {
        Some("leave") => {
            host.leave(pin.to_owned()).await?;
            Ok(Value::Null)
        }
        Some("invoke") => {
            let id = frame["id"].as_u64().context("missing id")?;
            let channel = frame["channel"]
                .as_str()
                .context("missing channel")?
                .to_owned();
            let Value::Array(args) = frame["args"].take() else {
                anyhow::bail!("missing args")
            };
            Ok(match host.invoke(pin.to_owned(), id, channel, args).await {
                Ok(value) => json!({"t":"result","id":id,"ok":true,"value":value}),
                Err(_) => {
                    json!({"t":"result","id":id,"ok":false,"error":{"message":"Request unavailable or refused."}})
                }
            })
        }
        _ => Ok(Value::Null),
    }
}

async fn send(ws: &mut WebSocket, frame: Value) -> Result<()> {
    timeout(TIMEOUT, ws.send(Message::Text(frame.to_string().into()))).await??;
    Ok(())
}

fn shallow(value: &Value, remaining: u8) -> bool {
    if remaining == 0 {
        return false;
    }
    match value {
        Value::Array(list) => list.iter().all(|v| shallow(v, remaining - 1)),
        Value::Object(fields) => fields.values().all(|v| shallow(v, remaining - 1)),
        _ => true,
    }
}
