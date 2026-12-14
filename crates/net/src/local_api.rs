use std::{
    io,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
};

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::{Request, client::conn::http1, header};
use hyper_util::rt::TokioIo;
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::net::UnixStream;

const SYSTEM_SOCKET: &str = "/var/run/tailscale/tailscaled.sock";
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
    #[serde(rename = "StableTailnetID")]
    stable_tailnet_id: String,
    #[serde(rename = "ComputedName")]
    computed_name: String,
}

#[derive(Deserialize)]
struct Status {
    #[serde(rename = "Self")]
    this: StatusNode,
    #[serde(rename = "CurrentTailnet")]
    tailnet: StatusTailnet,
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

#[derive(Deserialize)]
struct StatusTailnet {
    #[serde(rename = "StableID")]
    stable_id: String,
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
        Ok(PeerIdentity {
            node_key: NodeKey(whois.node.stable_id),
            tailnet_id: TailnetId(whois.node.stable_tailnet_id),
            device_name: whois.node.computed_name,
        })
    }

    pub async fn status(&self) -> Result<LocalStatus, LocalApiError> {
        let status: Status = self.get("/localapi/v0/status?peers=false").await?;
        let address = status
            .this
            .addresses
            .first()
            .copied()
            .ok_or(LocalApiError::NoAddress)?;
        let device_name = status
            .this
            .dns_name
            .split('.')
            .next()
            .unwrap_or_default()
            .to_owned();
        Ok(LocalStatus {
            identity: PeerIdentity {
                node_key: NodeKey(status.this.stable_id),
                tailnet_id: TailnetId(status.tailnet.stable_id),
                device_name,
            },
            address,
        })
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, LocalApiError> {
        let stream = UnixStream::connect(&self.socket).await?;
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
