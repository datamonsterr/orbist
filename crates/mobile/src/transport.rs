use super::*;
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
use tokio::{sync::Semaphore, time::timeout};

const TIMEOUT: Duration = Duration::from_secs(10);

impl Host {
    pub async fn serve(self, listener: TcpListener) -> Result<()> {
        ensure!(
            listener.local_addr()? == self.addr,
            "listener address mismatch"
        );
        let slots = Arc::new(Semaphore::new(64));
        loop {
            let permit = slots.clone().acquire_owned().await?;
            let (tcp, _) = listener.accept().await?;
            let host = self.clone();
            tokio::spawn(async move {
                let Ok(Ok(stream)) = timeout(TIMEOUT, host.tls.accept(tcp)).await else {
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
                let permit = Arc::new(permit);
                let app = Router::new()
                    .route(
                        "/pair",
                        post(move |Json(body): Json<Value>| async move {
                            pair_host.pair(pair_pin, body)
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
                                let phone = host
                                    .lock()
                                    .ok()
                                    .and_then(|inner| inner.data.phones.get(&pin).cloned());
                                let Some(phone) = phone else {
                                    return StatusCode::UNAUTHORIZED.into_response();
                                };
                                ws.max_message_size(65536).max_frame_size(65536).on_upgrade(
                                    move |socket| async move {
                                        let _permit = permit;
                                        host.session(socket, pin, phone).await.ok();
                                    },
                                )
                            },
                        ),
                    )
                    .layer(DefaultBodyLimit::max(4096));
                // URLSession can reuse the authenticated preflight socket for the
                // one-use POST. Keep the time bound across both requests.
                timeout(
                    TIMEOUT,
                    hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
                        .with_upgrades(),
                )
                .await
                .ok();
            });
        }
    }

    pub(super) fn pair(&self, pin: String, body: Value) -> (StatusCode, Json<Value>) {
        let refuse = |status, reason| (status, Json(json!({"refused":reason})));
        let failed = refuse(StatusCode::INTERNAL_SERVER_ERROR, "unavailable");
        let Ok(mut inner) = self.lock() else {
            return failed;
        };
        let name = body["name"].as_str().unwrap_or("").trim();
        let system = body["system"].as_str().unwrap_or("");
        if body["kind"] != "view"
            || !matches!(system, "ios" | "android")
            || name.is_empty()
            || name.len() > 256
            || name.chars().any(char::is_control)
        {
            return refuse(StatusCode::BAD_REQUEST, "malformed");
        }
        let Some(code) = body["code"].as_str().filter(|code| !code.is_empty()) else {
            return refuse(StatusCode::BAD_REQUEST, "malformed");
        };
        let submitted = digest(&SHA256, code.as_bytes());
        let now = Instant::now();
        if let Some((used, expiry)) = &inner.used_invite {
            if now >= *expiry {
                inner.used_invite = None;
            } else if submitted.as_ref() == used.as_ref() {
                return refuse(StatusCode::GONE, "used");
            }
        }
        let Some((_, expiry)) = inner
            .invite
            .as_ref()
            .filter(|(active, _)| submitted.as_ref() == active.as_ref())
        else {
            return refuse(StatusCode::UNAUTHORIZED, "unknown");
        };
        if now >= *expiry {
            return refuse(StatusCode::GONE, "expired");
        }
        if inner.data.phones.contains_key(&pin) && body["again"] != true {
            return refuse(StatusCode::CONFLICT, "paired");
        }
        let Ok(id) = token() else { return failed };
        let mut next = inner.data.clone();
        next.phones.insert(
            pin,
            Phone {
                id: id.clone(),
                name: name.into(),
                system: system.into(),
            },
        );
        inner.used_invite = inner.invite.take();
        if inner.commit(next).is_err() {
            return failed;
        }
        inner.changes.send(Arc::new(Value::Null)).ok();
        inner
            .events
            .send(json!({"paired":id,"name":name,"system":system}))
            .ok();
        (
            StatusCode::CREATED,
            Json(json!({"kind":"view","deviceId":self.pin})),
        )
    }

    async fn session(&self, mut ws: WebSocket, pin: String, phone: Phone) -> Result<()> {
        let Some(Ok(Message::Text(text))) = timeout(TIMEOUT, ws.recv()).await? else {
            return Ok(());
        };
        let hello: Value = serde_json::from_str(&text)?;
        ensure!(
            hello["t"] == "hello"
                && hello["as"] == "view"
                && hello["system"] == phone.system
                && hello["protocolVersion"]
                    .as_str()
                    .is_some_and(|v| v.starts_with("16.")),
            "wrong role or version"
        );
        let (mut changes, seq) = {
            let inner = self.lock()?;
            ensure!(inner.authorized(&pin, &phone), "removed");
            (inner.changes.subscribe(), inner.seq)
        };
        let welcome = json!({
            "t":"welcome", "epoch":self.pin, "seq":seq, "catchUp":"reload",
            "access":"full", "protocolVersion":"16.0.0", "name":"Orbist",
            "changes":["card-annotations","removal-notice"]
        });
        send(&mut ws, welcome).await?;
        loop {
            let outgoing = tokio::select! {
                change = changes.recv() => change?.as_ref().clone(),
                incoming = ws.recv() => match incoming.transpose()? {
                    Some(Message::Text(text)) => {
                        let request: Value = serde_json::from_str(&text)?;
                        ensure!(shallow(&request, 16), "frame too deeply nested");
                        let mut inner = self.lock()?;
                        if !inner.authorized(&pin, &phone) {
                            Value::Null
                        } else {
                            inner.respond(&phone.id, &self.pin, &request)?
                        }
                    }
                    Some(Message::Ping(_) | Message::Pong(_)) => continue,
                    _ => break,
                },
            };
            if !self.lock()?.authorized(&pin, &phone) {
                timeout(
                    TIMEOUT,
                    ws.send(Message::Close(Some(CloseFrame {
                        code: 4401,
                        reason: "removed".into(),
                    }))),
                )
                .await??;
                break;
            }
            if !outgoing.is_null() {
                send(&mut ws, outgoing).await?;
            }
        }
        Ok(())
    }
}

impl Inner {
    fn respond(&mut self, device: &str, host: &str, frame: &Value) -> Result<Value> {
        match frame["t"].as_str() {
            Some("leave") => {
                self.revoke(device)?;
                Ok(Value::Null)
            }
            Some("invoke") => {
                let id = frame["id"].as_u64().context("missing id")?;
                let channel = frame["channel"].as_str().context("missing channel")?;
                let args = frame["args"].as_array().context("missing args")?;
                Ok(match self.invoke(device, host, channel, args) {
                    Ok(value) => json!({"t":"result","id":id,"ok":true,"value":value}),
                    Err(_) => {
                        json!({"t":"result","id":id,"ok":false,"error":{"message":"Request unavailable or refused."}})
                    }
                })
            }
            _ => Ok(Value::Null),
        }
    }

    fn authorized(&self, pin: &str, phone: &Phone) -> bool {
        self.data.phones.get(pin).is_some_and(|p| p.id == phone.id)
    }
}

async fn send(ws: &mut WebSocket, frame: Value) -> Result<()> {
    timeout(TIMEOUT, ws.send(Message::Text(frame.to_string().into()))).await??;
    Ok(())
}

// Leave room for the history and thread envelopes on reload.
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
