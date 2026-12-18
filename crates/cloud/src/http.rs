use crate::Reason;
use std::{
    io::{Read, Write},
    path::PathBuf,
    time::Duration,
};

const LIMIT: u64 = 20 * 1024 * 1024;
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Req {
    pub method: &'static str,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}
impl Req {
    #[must_use]
    pub fn new(method: &'static str, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            headers: vec![],
            body: vec![],
        }
    }
    #[must_use]
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }
    #[must_use]
    pub fn body(mut self, bytes: Vec<u8>) -> Self {
        self.body = bytes;
        self
    }
    pub fn json(self, value: &impl serde::Serialize) -> Result<Self, Reason> {
        let bytes = serde_json::to_vec(value).map_err(|_| Reason::Invalid)?;
        Ok(self.header("content-type", "application/json").body(bytes))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resp {
    pub status: u16,
    pub body: Vec<u8>,
}
impl Resp {
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, Reason> {
        serde_json::from_slice(&self.body).map_err(|_| Reason::Corrupt)
    }
}

pub trait Transport: Send + Sync {
    fn send(&self, request: &Req) -> Result<Resp, Reason>;
}

pub struct Https {
    agent: ureq::Agent,
    base: String,
}
impl Https {
    pub fn new(base: &str) -> Result<Self, Reason> {
        Self::with(base, ureq::tls::TlsConfig::default())
    }
    pub fn trusting(base: &str, pem: &[u8]) -> Result<Self, Reason> {
        let roots: Vec<_> = ureq::tls::parse_pem(pem)
            .filter_map(|item| match item.ok()? {
                ureq::tls::PemItem::Certificate(cert) => Some(cert),
                _ => None,
            })
            .collect();
        if roots.is_empty() {
            return Err(Reason::Invalid);
        }
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::new_with_certs(&roots))
            .build();
        Self::with(base, tls)
    }
    fn with(base: &str, tls: ureq::tls::TlsConfig) -> Result<Self, Reason> {
        orbist_trace::skip!("Validate private provider endpoints without logging them");
        let loopback = ["http://127.0.0.1", "http://localhost", "http://[::1]"]
            .iter()
            .any(|p| {
                base.strip_prefix(p).is_some_and(|rest| {
                    rest.is_empty()
                        || rest.starts_with('/')
                        || rest.strip_prefix(':').is_some_and(|port| {
                            port.split('/')
                                .next()
                                .is_some_and(|v| v.parse::<u16>().is_ok())
                        })
                })
            });
        if !(loopback || base.starts_with("https://")) {
            return Err(Reason::Invalid);
        }
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(PATIENCE))
            .max_redirects(0)
            .proxy(None)
            .tls_config(tls)
            .http_status_as_error(false)
            .build()
            .into();
        Ok(Self {
            agent,
            base: base.trim_end_matches('/').to_owned(),
        })
    }
}
impl Transport for Https {
    fn send(&self, request: &Req) -> Result<Resp, Reason> {
        let mut builder = ureq::http::Request::builder()
            .method(request.method)
            .uri(format!("{}{}", self.base, request.path));
        for (name, value) in &request.headers {
            builder = builder.header(name, value);
        }
        let built = builder
            .body(request.body.clone())
            .map_err(|_| Reason::Invalid)?;
        let mut response = self.agent.run(built).map_err(|_| Reason::Offline)?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(LIMIT)
            .read_to_vec()
            .map_err(|_| Reason::Offline)?;
        Ok(Resp { status, body })
    }
}

#[cfg(unix)]
pub struct UnixSocket(pub PathBuf);
#[cfg(unix)]
impl Transport for UnixSocket {
    fn send(&self, request: &Req) -> Result<Resp, Reason> {
        let mut stream =
            std::os::unix::net::UnixStream::connect(&self.0).map_err(|_| Reason::Offline)?;
        stream
            .set_read_timeout(Some(PATIENCE))
            .map_err(|_| Reason::Offline)?;
        let mut head = format!(
            "{} {} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n",
            request.method,
            request.path,
            request.body.len()
        );
        for (name, value) in &request.headers {
            if name
                .bytes()
                .chain(value.bytes())
                .any(|b| b == b'\r' || b == b'\n')
            {
                return Err(Reason::Invalid);
            }
            head.push_str(&[name.as_str(), ": ", value.as_str(), "\r\n"].concat());
        }
        head.push_str("\r\n");
        stream
            .write_all(head.as_bytes())
            .and_then(|()| stream.write_all(&request.body))
            .map_err(|_| Reason::Offline)?;
        let mut raw = Vec::new();
        stream
            .take(LIMIT)
            .read_to_end(&mut raw)
            .map_err(|_| Reason::Offline)?;
        parse(&raw)
    }
}

#[cfg(not(unix))]
pub struct UnixSocket(pub PathBuf);
#[cfg(not(unix))]
impl Transport for UnixSocket {
    fn send(&self, _: &Req) -> Result<Resp, Reason> {
        Err(Reason::Unsupported)
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse(raw: &[u8]) -> Result<Resp, Reason> {
    let split = find(raw, b"\r\n\r\n").ok_or(Reason::Corrupt)?;
    let head = std::str::from_utf8(&raw[..split]).map_err(|_| Reason::Corrupt)?;
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or(Reason::Corrupt)?;
    let mut length = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err(Reason::Corrupt);
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.parse::<usize>().map_err(|_| Reason::Corrupt)?);
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value.eq_ignore_ascii_case("chunked")
        {
            chunked = true;
        }
    }
    let rest = &raw[split + 4..];
    let body = if chunked {
        unchunk(rest)?
    } else if let Some(length) = length {
        rest.get(..length).ok_or(Reason::Corrupt)?.to_vec()
    } else {
        rest.to_vec()
    };
    Ok(Resp { status, body })
}

fn unchunk(mut rest: &[u8]) -> Result<Vec<u8>, Reason> {
    let mut out = Vec::new();
    loop {
        let line = find(rest, b"\r\n").ok_or(Reason::Corrupt)?;
        let size = std::str::from_utf8(&rest[..line])
            .ok()
            .and_then(|s| usize::from_str_radix(s.split(';').next()?.trim(), 16).ok())
            .ok_or(Reason::Corrupt)?;
        rest = &rest[line + 2..];
        if size == 0 {
            return Ok(out);
        }
        out.extend_from_slice(rest.get(..size).ok_or(Reason::Corrupt)?);
        rest = rest.get(size + 2..).ok_or(Reason::Corrupt)?;
    }
}

#[must_use]
pub fn status(code: u16) -> Reason {
    match code {
        401 | 403 => Reason::Denied,
        402 => Reason::Paid,
        404 | 410 | 412 => Reason::Stale,
        409 => Reason::Conflict,
        423 => Reason::Locked,
        426 => Reason::Incompatible,
        429 => Reason::FairUse,
        413 | 507 => Reason::Full(crate::Resource::Storage),
        400 | 422 => Reason::Invalid,
        _ => Reason::Unavailable,
    }
}
