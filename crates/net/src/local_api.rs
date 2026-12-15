use std::{
    io,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
};

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::{Request, client::conn::http1, header};
use hyper_util::rt::TokioIo;
use orbist_protocol::PeerIdentity;
use serde::{Deserialize, de::DeserializeOwned};

use crate::embedded_identity;

#[cfg(unix)]
const SYSTEM_SOCKET: &str = "/var/run/tailscale/tailscaled.sock";
#[cfg(windows)]
const SYSTEM_SOCKET: &str = r"\\.\pipe\ProtectedPrefix\Administrators\Tailscale\tailscaled";
const LOCAL_HOST: &str = "local-tailscaled.sock";

#[derive(Debug, thiserror::Error)]
pub enum LocalApiError {
    #[error("cannot reach tailscaled: {0}")]
    Io(#[from] io::Error),
    #[error("tailscaled exchange failed: {0}")]
    Http(#[from] hyper::Error),
    #[error("invalid tailscaled request: {0}")]
    Request(#[from] hyper::http::Error),
    #[error("tailscaled answered with status {0}")]
    Status(u16),
    #[error("unexpected tailscaled response: {0}")]
    Decode(#[from] serde_json::Error),
    #[error("this device has no tailnet address")]
    NoAddress,
    #[error("node name carries no tailnet")]
    NoTailnet,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalStatus {
    pub identity: PeerIdentity,
    pub address: IpAddr,
}

#[derive(Deserialize)]
struct Whois {
    #[serde(rename = "Node")]
    node: WhoisNode,
}

#[derive(Deserialize)]
struct WhoisNode {
    #[serde(rename = "StableID")]
    stable_id: String,
    #[serde(rename = "Name")]
    name: String,
}

#[derive(Deserialize)]
struct Status {
    #[serde(rename = "Self")]
    this: StatusNode,
}

#[derive(Deserialize)]
struct StatusNode {
    #[serde(rename = "ID")]
    stable_id: String,
    #[serde(rename = "DNSName")]
    dns_name: String,
    #[serde(rename = "TailscaleIPs")]
    addresses: Vec<IpAddr>,
}

fn identity(stable_id: &str, fqdn: &str) -> Result<PeerIdentity, LocalApiError> {
    let name = fqdn.strip_suffix('.').unwrap_or(fqdn);
    name.split_once('.')
        .and_then(|(hostname, tailnet)| embedded_identity(stable_id, hostname, Some(tailnet)))
        .ok_or(LocalApiError::NoTailnet)
}

#[derive(Debug, Clone)]
pub struct LocalApi {
    socket: PathBuf,
}

impl LocalApi {
    #[must_use]
    pub fn new(socket: PathBuf) -> Self {
        Self { socket }
    }

    #[must_use]
    pub fn system() -> Self {
        Self::new(PathBuf::from(SYSTEM_SOCKET))
    }

    pub async fn whois(&self, address: SocketAddr) -> Result<PeerIdentity, LocalApiError> {
        let whois: Whois = self
            .get(&format!("/localapi/v0/whois?addr={address}"))
            .await?;
        identity(&whois.node.stable_id, &whois.node.name)
    }

    pub async fn status(&self) -> Result<LocalStatus, LocalApiError> {
        let status: Status = self.get("/localapi/v0/status?peers=false").await?;
        let address = status
            .this
            .addresses
            .first()
            .copied()
            .ok_or(LocalApiError::NoAddress)?;
        Ok(LocalStatus {
            identity: identity(&status.this.stable_id, &status.this.dns_name)?,
            address,
        })
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, LocalApiError> {
        let stream = connect(&self.socket).await?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
        let driver = tokio::spawn(connection);
        let request = Request::get(path)
            .header(header::HOST, LOCAL_HOST)
            .body(Empty::<Bytes>::new())?;
        let response = sender.send_request(request).await?;
        let status = response.status();
        let body = response.into_body().collect().await?.to_bytes();
        driver.abort();
        if !status.is_success() {
            return Err(LocalApiError::Status(status.as_u16()));
        }
        Ok(serde_json::from_slice(&body)?)
    }
}

#[cfg(unix)]
async fn connect(socket: &Path) -> io::Result<tokio::net::UnixStream> {
    tokio::net::UnixStream::connect(socket).await
}

#[cfg(windows)]
async fn connect(pipe: &Path) -> io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    std::future::ready(tokio::net::windows::named_pipe::ClientOptions::new().open(pipe)).await
}
