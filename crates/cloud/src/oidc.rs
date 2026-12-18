use crate::{
    Claims, Id, Issuer, OidcClient, Reason, Secrets, Subject, Transport, digest,
    http::{Req, status},
    random,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use zeroize::Zeroizing;

const GOOGLE_AUTHORIZE: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GITHUB_AUTHORIZE: &str = "https://github.com/login/oauth/authorize";
const GOOGLE_ISSUERS: [&str; 2] = ["https://accounts.google.com", "accounts.google.com"];
const PATIENCE: Duration = Duration::from_secs(300);

#[derive(Debug, PartialEq, Eq)]
pub struct Callback {
    pub code: String,
    pub state: String,
}

pub type Opener = Box<dyn Fn(&str) -> Result<(), Reason> + Send + Sync>;

pub trait Authorizer: Send + Sync {
    fn redirect_uri(&self) -> String;
    fn authorize(&self, url: &str) -> Result<Callback, Reason>;
}

pub struct Loopback {
    listener: TcpListener,
    open: Opener,
}

impl Loopback {
    pub fn bind(open: Opener) -> Result<Self, Reason> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|_| Reason::Unavailable)?;
        Ok(Self { listener, open })
    }
    fn address(&self) -> Result<SocketAddr, Reason> {
        self.listener.local_addr().map_err(|_| Reason::Unavailable)
    }
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if bytes.len() >= i + 3 => {
                let pair = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(byte) = u8::from_str_radix(pair, 16) {
                    out.push(byte);
                    i += 2;
                } else {
                    out.push(b'%');
                }
            }
            other => out.push(other),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn serve(listener: &TcpListener) -> Result<Callback, Reason> {
    let (mut stream, _) = listener.accept().map_err(|_| Reason::Unavailable)?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|_| Reason::Unavailable)?;
    let mut raw = Vec::new();
    let mut buffer = [0; 1024];
    while !raw.windows(4).any(|w| w == b"\r\n\r\n") && raw.len() < 8192 {
        let read = stream.read(&mut buffer).map_err(|_| Reason::Offline)?;
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..read]);
    }
    let text = String::from_utf8_lossy(&raw);
    let line = text.lines().next().unwrap_or_default();
    let target = line
        .strip_prefix("GET ")
        .and_then(|rest| rest.split(' ').next())
        .ok_or(Reason::Invalid)?;
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut code = None;
    let mut state = None;
    let mut error = false;
    for pair in query.split('&') {
        match pair.split_once('=') {
            Some(("code", v)) => code = Some(decode(v)),
            Some(("state", v)) => state = Some(decode(v)),
            Some(("error", _)) => error = true,
            _ => {}
        }
    }
    let ok = path == "/callback" && !error && code.is_some() && state.is_some();
    let body = if ok {
        "Orbist sign-in finished. You can close this window."
    } else {
        "Orbist sign-in was not completed."
    };
    let reply = format!(
        "HTTP/1.1 {} X\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        if ok { 200 } else { 400 },
        body.len()
    );
    stream
        .write_all(reply.as_bytes())
        .map_err(|_| Reason::Offline)?;
    match (ok, code, state) {
        (true, Some(code), Some(state)) => Ok(Callback { code, state }),
        _ => Err(Reason::Denied),
    }
}

impl Authorizer for Loopback {
    fn redirect_uri(&self) -> String {
        self.address().map_or_else(
            |_| String::new(),
            |a| format!("http://127.0.0.1:{}/callback", a.port()),
        )
    }
    fn authorize(&self, url: &str) -> Result<Callback, Reason> {
        orbist_trace::skip!("The authorization URL and browser response contain sensitive data");
        let address = self.address()?;
        let listener = self.listener.try_clone().map_err(|_| Reason::Unavailable)?;
        let (send, receive) = mpsc::channel();
        let worker = std::thread::spawn(move || drop(send.send(serve(&listener))));
        if let Err(error) = (self.open)(url) {
            drop(TcpStream::connect(address));
            drop(worker.join());
            return Err(error);
        }
        let outcome = receive.recv_timeout(PATIENCE);
        if outcome.is_err() {
            drop(TcpStream::connect(address));
        }
        drop(worker.join());
        outcome.map_err(|_| Reason::Offline)?
    }
}

pub struct OidcProvider {
    client: String,
    secret: String,
    authorize: String,
    scope: &'static str,
    token: Box<dyn Transport>,
    token_path: String,
    user: Option<(Box<dyn Transport>, String)>,
}

impl OidcProvider {
    #[must_use]
    pub fn github(
        client: &str,
        secret: &str,
        token: Box<dyn Transport>,
        user: Box<dyn Transport>,
    ) -> Self {
        Self {
            client: client.to_owned(),
            secret: secret.to_owned(),
            authorize: GITHUB_AUTHORIZE.to_owned(),
            scope: "read:user",
            token,
            token_path: "/login/oauth/access_token".to_owned(),
            user: Some((user, "/user".to_owned())),
        }
    }
    #[must_use]
    pub fn google(client: &str, secret: &str, token: Box<dyn Transport>) -> Self {
        Self {
            client: client.to_owned(),
            secret: secret.to_owned(),
            authorize: GOOGLE_AUTHORIZE.to_owned(),
            scope: "openid email",
            token,
            token_path: "/token".to_owned(),
            user: None,
        }
    }
    #[must_use]
    pub fn authorizing_at(mut self, url: &str) -> Self {
        url.clone_into(&mut self.authorize);
        self
    }
}

pub struct Directory {
    pub transport: Box<dyn Transport>,
}

pub struct HttpOidc {
    github: Option<OidcProvider>,
    google: Option<OidcProvider>,
    authorizer: Box<dyn Authorizer>,
    secrets: Arc<dyn Secrets>,
    directory: Option<Directory>,
    session: Mutex<Option<(Subject, Zeroizing<String>)>>,
    now: fn() -> u64,
}

fn clock() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[derive(Deserialize)]
struct Tokens {
    access_token: Option<String>,
    id_token: Option<String>,
}

impl HttpOidc {
    #[must_use]
    pub fn new(authorizer: Box<dyn Authorizer>, secrets: Arc<dyn Secrets>) -> Self {
        Self {
            github: None,
            google: None,
            authorizer,
            secrets,
            directory: None,
            session: Mutex::new(None),
            now: clock,
        }
    }
    #[must_use]
    pub fn with(mut self, issuer: Issuer, provider: OidcProvider) -> Self {
        match issuer {
            Issuer::GitHub => self.github = Some(provider),
            Issuer::Google => self.google = Some(provider),
        }
        self
    }
    #[must_use]
    pub fn with_directory(mut self, directory: Directory) -> Self {
        self.directory = Some(directory);
        self
    }
    #[must_use]
    pub fn at(mut self, now: fn() -> u64) -> Self {
        self.now = now;
        self
    }
    fn provider(&self, issuer: Issuer) -> Result<&OidcProvider, Reason> {
        match issuer {
            Issuer::GitHub => self.github.as_ref(),
            Issuer::Google => self.google.as_ref(),
        }
        .ok_or(Reason::Unsupported)
    }
}

fn claims(issuer: Issuer, token: &str, client: &str, nonce: &str) -> Result<Value, Reason> {
    let mut parts = token.split('.');
    let (Some(_), Some(payload), Some(_), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Reason::Denied);
    };
    let bytes = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| Reason::Denied)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| Reason::Denied)?;
    let issuer_ok = value["iss"]
        .as_str()
        .is_some_and(|iss| issuer == Issuer::Google && GOOGLE_ISSUERS.contains(&iss));
    let audience_ok = match &value["aud"] {
        Value::String(aud) => aud == client,
        Value::Array(list) => list.len() == 1 && list[0] == client,
        _ => false,
    };
    if !issuer_ok || !audience_ok || value["nonce"] != nonce {
        return Err(Reason::Denied);
    }
    Ok(value)
}

impl OidcClient for HttpOidc {
    fn audience(&self, issuer: Issuer) -> Option<String> {
        self.provider(issuer).ok().map(|p| p.client.clone())
    }
    fn available(&self, issuer: Issuer) -> bool {
        orbist_trace::skip!("Check the current client secret without recording it");
        self.provider(issuer)
            .is_ok_and(|p| self.secrets.secret(&p.secret).is_ok())
    }
    fn authenticate(&self, issuer: Issuer, nonce: &[u8; 32]) -> Result<Claims, Reason> {
        orbist_trace::skip!("OAuth exchanges contain authentication codes and tokens");
        let provider = self.provider(issuer)?;
        let secret = self.secrets.secret(&provider.secret)?;
        let verifier = URL_SAFE_NO_PAD.encode(random::<32>());
        let challenge = URL_SAFE_NO_PAD.encode(digest(verifier.as_bytes()));
        let state = URL_SAFE_NO_PAD.encode(random::<16>());
        let nonce_text = URL_SAFE_NO_PAD.encode(nonce);
        let redirect = self.authorizer.redirect_uri();
        let mut url = format!(
            "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
            provider.authorize,
            encode(&provider.client),
            encode(&redirect),
            encode(provider.scope),
            encode(&state),
            encode(&challenge),
        );
        if issuer == Issuer::Google {
            url.push_str(&["&nonce=", &encode(&nonce_text)].concat());
        }
        let callback = self.authorizer.authorize(&url)?;
        if callback.state != state {
            return Err(Reason::Denied);
        }
        let form = format!(
            "grant_type=authorization_code&code={}&redirect_uri={}&client_id={}&client_secret={}&code_verifier={}",
            encode(&callback.code),
            encode(&redirect),
            encode(&provider.client),
            encode(secret.as_str()),
            encode(&verifier),
        );
        let exchange = Req::new("POST", provider.token_path.clone())
            .header("content-type", "application/x-www-form-urlencoded")
            .header("accept", "application/json")
            .body(form.into_bytes());
        let response = provider.token.send(&exchange)?;
        if response.status != 200 {
            return Err(status(response.status));
        }
        let tokens: Tokens = response.json()?;
        let now = (self.now)();
        let (claims, bearer) = match issuer {
            Issuer::Google => {
                let id = tokens.id_token.ok_or(Reason::Denied)?;
                let value = claims(issuer, &id, &provider.client, &nonce_text)?;
                let claims = Claims {
                    issuer,
                    audience: provider.client.clone(),
                    login: None,
                    subject: value["sub"].as_str().ok_or(Reason::Denied)?.to_owned(),
                    email: value["email"].as_str().unwrap_or_default().to_owned(),
                    nonce: *nonce,
                    expires: value["exp"].as_u64().ok_or(Reason::Denied)?,
                };
                (claims, id)
            }
            Issuer::GitHub => {
                let access = tokens.access_token.ok_or(Reason::Denied)?;
                let (user, path) = provider.user.as_ref().ok_or(Reason::Unsupported)?;
                let profile = user.send(
                    &Req::new("GET", path.clone())
                        .header("authorization", format!("Bearer {access}"))
                        .header("accept", "application/vnd.github+json")
                        .header("user-agent", "orbist"),
                )?;
                if profile.status != 200 {
                    return Err(status(profile.status));
                }
                let value: Value = profile.json()?;
                let claims = Claims {
                    issuer,
                    audience: provider.client.clone(),
                    login: value["login"].as_str().map(str::to_owned),
                    subject: value["id"].as_u64().ok_or(Reason::Denied)?.to_string(),
                    email: value["email"].as_str().unwrap_or_default().to_owned(),
                    nonce: *nonce,
                    expires: now + 300,
                };
                (claims, access)
            }
        };
        if claims.expires <= now {
            return Err(Reason::Denied);
        }
        if self.directory.is_none() {
            return Ok(claims);
        }
        *self.session.lock().map_err(|_| Reason::Unavailable)? = Some((
            Subject {
                issuer,
                subject: claims.subject.clone(),
            },
            Zeroizing::new(bearer),
        ));
        Ok(claims)
    }
    fn discover(&self, subject: &Subject) -> Result<Vec<Id>, Reason> {
        orbist_trace::skip!("Only the signed-in service view may expose locked workspace IDs");
        let Some(directory) = &self.directory else {
            return Ok(Vec::new());
        };
        let bearer = {
            let session = self.session.lock().map_err(|_| Reason::Unavailable)?;
            match session.as_ref() {
                Some((known, bearer)) if known == subject => bearer.clone(),
                _ => return Err(Reason::Denied),
            }
        };
        let issuer = match subject.issuer {
            Issuer::GitHub => "github",
            Issuer::Google => "google",
        };
        let request = Req::new("GET", "/v1/discovery")
            .header("authorization", format!("Bearer {}", bearer.as_str()))
            .header("x-orbist-issuer", issuer);
        let response = directory.transport.send(&request)?;
        if response.status != 200 {
            return Err(status(response.status));
        }
        let listed: Value = response.json()?;
        listed["workspaces"]
            .as_array()
            .ok_or(Reason::Corrupt)?
            .iter()
            .map(|v| Id::new(v.as_u64().ok_or(Reason::Corrupt)?))
            .collect()
    }
}
