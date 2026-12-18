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

#[cfg(all(unix, not(target_os = "macos")))]
const SYSTEM_SOCKETS: &[&str] = &[
    "/var/run/tailscale/tailscaled.sock",
    "/run/tailscale/tailscaled.sock",
];
#[cfg(target_os = "macos")]
const SYSTEM_SOCKETS: &[&str] = &[
    "/var/run/tailscaled.socket",
    "/var/run/tailscale/tailscaled.sock",
];
#[cfg(windows)]
const SYSTEM_SOCKETS: &[&str] = &[r"\\.\pipe\ProtectedPrefix\Administrators\Tailscale\tailscaled"];
const LOCAL_HOST: &str = "local-tailscaled.sock";

fn resolve_socket<P: AsRef<Path>>(candidates: &[P]) -> Option<PathBuf> {
    orbist_trace::skip!("Pure socket path lookup; callers record connection outcomes");
    candidates
        .iter()
        .map(AsRef::as_ref)
        .find(|path| path.exists())
        .map(Path::to_path_buf)
}

#[must_use]
pub fn system_socket() -> Option<PathBuf> {
    orbist_trace::skip!("Socket path helper; callers record Tailscale status changes");
    resolve_socket(SYSTEM_SOCKETS)
}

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
    #[serde(rename = "Peer", default, deserialize_with = "null_as_default")]
    peers: std::collections::BTreeMap<String, serde_json::Value>,
}

fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    orbist_trace::skip!("Normalizes nullable collections in polled Tailscale status replies");
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Deserialize)]
struct StatusNode {
    #[serde(rename = "ID")]
    stable_id: String,
    #[serde(rename = "DNSName")]
    dns_name: String,
    #[serde(rename = "TailscaleIPs", default, deserialize_with = "null_as_default")]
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
        orbist_trace::skip!("Client constructor; callers record Tailscale status changes");
        Self::new(system_socket().unwrap_or_else(|| PathBuf::from(SYSTEM_SOCKETS[0])))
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

    pub async fn peers(&self) -> Result<Vec<LocalStatus>, LocalApiError> {
        orbist_trace::skip!("Queries Tailscale peers without auto-pairing them");
        let status: Status = self.get("/localapi/v0/status?peers=true").await?;
        let mut peers = Vec::new();
        for peer in status.peers.into_values() {
            let Ok(peer) = serde_json::from_value::<StatusNode>(peer) else {
                continue;
            };
            let Some(address) = peer.addresses.first().copied() else {
                continue;
            };
            let Ok(identity) = identity(&peer.stable_id, &peer.dns_name) else {
                continue;
            };
            peers.push(LocalStatus { identity, address });
        }
        Ok(peers)
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, LocalApiError> {
        orbist_trace::skip!("Polled by the desktop probe; callers record Tailscale status changes");
        let stream = connect(&self.socket).await?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
        let _driver = AbortOnDrop(tokio::spawn(connection));
        let request = Request::get(path)
            .header(header::HOST, LOCAL_HOST)
            .body(Empty::<Bytes>::new())?;
        let response = sender.send_request(request).await?;
        let status = response.status();
        let body = response.into_body().collect().await?.to_bytes();
        if !status.is_success() {
            return Err(LocalApiError::Status(status.as_u16()));
        }
        Ok(serde_json::from_slice(&body)?)
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<Result<(), hyper::Error>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        orbist_trace::skip!("Releases the connection task when a request ends or is cancelled");
        self.0.abort();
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

#[cfg(test)]
mod tests {
    use std::fs;

    use super::resolve_socket;

    #[test]
    fn picks_default_socket_when_present() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else {
            return;
        };
        let default = dir.path().join("var-run-tailscaled.sock");
        let fallback = dir.path().join("run-tailscaled.sock");
        assert!(fs::write(&default, b"").is_ok());
        assert!(fs::write(&fallback, b"").is_ok());
        assert_eq!(resolve_socket(&[&default, &fallback]), Some(default));
    }

    #[test]
    fn picks_fallback_socket_when_default_is_missing() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else {
            return;
        };
        let default = dir.path().join("var-run-tailscaled.sock");
        let fallback = dir.path().join("run-tailscaled.sock");
        assert!(fs::write(&fallback, b"").is_ok());
        assert_eq!(resolve_socket(&[&default, &fallback]), Some(fallback));
    }

    #[test]
    fn returns_none_when_no_socket_exists() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else {
            return;
        };
        let default = dir.path().join("var-run-tailscaled.sock");
        let fallback = dir.path().join("run-tailscaled.sock");
        assert_eq!(resolve_socket(&[&default, &fallback]), None);
    }
}
