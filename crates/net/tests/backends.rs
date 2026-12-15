#![allow(clippy::unwrap_used, clippy::panic)]

use std::net::SocketAddr;
#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
use orbist_net::LocalApi;
use orbist_net::{
    Connection, EmbeddedConfig, EmbeddedNode, NetError, TailnetNode, TailscaleTransport, Transport,
    embedded_identity,
};
use orbist_protocol::PeerIdentity;
use tokio::net::{TcpListener, TcpStream};
#[cfg(unix)]
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
};

#[derive(Debug, Clone, Copy)]
enum Backend {
    #[cfg(unix)]
    System,
    Embedded,
}

const BACKENDS: &[Backend] = &[
    #[cfg(unix)]
    Backend::System,
    Backend::Embedded,
];

#[cfg(unix)]
fn serve_whois(name: &str, body: String) -> PathBuf {
    let path = std::env::temp_dir().join(format!("orbist-{name}-{}.sock", std::process::id()));
    std::fs::remove_file(&path).ok();
    let listener = UnixListener::bind(&path).unwrap();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            assert!(stream.read(&mut request).await.unwrap() > 0);
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    path
}

#[cfg_attr(not(unix), allow(clippy::unused_async))]
async fn identify(backend: Backend, stable_id: &str, fqdn: &str) -> Option<PeerIdentity> {
    match backend {
        #[cfg(unix)]
        Backend::System => {
            let body = format!(r#"{{"Node":{{"StableID":"{stable_id}","Name":"{fqdn}"}}}}"#);
            LocalApi::new(serve_whois(stable_id, body))
                .whois(SocketAddr::from(([100, 64, 0, 2], 1)))
                .await
                .ok()
        }
        Backend::Embedded => {
            let name = fqdn.strip_suffix('.').unwrap_or(fqdn);
            let (hostname, tailnet) = match name.split_once('.') {
                Some((hostname, tailnet)) => (hostname, Some(tailnet)),
                None => (name, None),
            };
            embedded_identity(stable_id, hostname, tailnet)
        }
    }
}

struct LoopbackNode {
    identity: PeerIdentity,
    remote: PeerIdentity,
    listener: TcpListener,
}

impl TailnetNode for LoopbackNode {
    type Stream = TcpStream;

    fn local_identity(&self) -> &PeerIdentity {
        &self.identity
    }

    fn local_address(&self) -> SocketAddr {
        self.listener.local_addr().unwrap()
    }

    async fn dial(&self, address: SocketAddr) -> Result<TcpStream, NetError> {
        Ok(TcpStream::connect(address).await?)
    }

    async fn accept(&self) -> Result<(TcpStream, SocketAddr), NetError> {
        Ok(self.listener.accept().await?)
    }

    fn whois(&self, _: SocketAddr) -> impl Future<Output = Result<PeerIdentity, NetError>> + Send {
        std::future::ready(Ok(self.remote.clone()))
    }
}

async fn transport(
    identity: PeerIdentity,
    remote: PeerIdentity,
) -> TailscaleTransport<LoopbackNode> {
    TailscaleTransport::new(LoopbackNode {
        identity,
        remote,
        listener: TcpListener::bind("127.0.0.1:0").await.unwrap(),
    })
}

#[tokio::test]
async fn both_backends_derive_the_same_identity() {
    let embedded = identify(Backend::Embedded, "nHome", "desk.acme.ts.net.").await;
    #[cfg(unix)]
    assert_eq!(
        identify(Backend::System, "nHome", "desk.acme.ts.net.").await,
        embedded
    );
    assert_eq!(embedded.unwrap().tailnet_id.0, "acme.ts.net");
}

#[tokio::test]
async fn both_backends_refuse_a_node_without_a_tailnet() {
    for &backend in BACKENDS {
        assert_eq!(
            identify(backend, "nBare", "desk").await,
            None,
            "{backend:?}"
        );
    }
}

#[tokio::test]
async fn pinning_is_identical_across_backends() {
    for &pinned_by in BACKENDS {
        for &seen_by in BACKENDS {
            let pinned = identify(pinned_by, "nPin", "desk.acme.ts.net.")
                .await
                .unwrap();
            let worker = identify(pinned_by, "nWorker", "box.acme.ts.net.")
                .await
                .unwrap();
            for (stable_id, fqdn) in [
                ("nPin", "desk.acme.ts.net."),
                ("nOther", "desk.acme.ts.net."),
                ("nPin", "desk.other.ts.net."),
            ] {
                let seen = identify(seen_by, stable_id, fqdn).await.unwrap();
                let home = transport(seen.clone(), worker.clone()).await;
                let dialer = transport(worker.clone(), seen.clone()).await;
                let result = dialer.connect(home.local_address(), &pinned).await;
                match (stable_id, fqdn) {
                    ("nOther", _) => {
                        assert!(matches!(result, Err(NetError::IdentityMismatch { .. })));
                    }
                    (_, "desk.other.ts.net.") => {
                        assert!(matches!(result, Err(NetError::ForeignTailnet { .. })));
                    }
                    _ => assert_eq!(result.unwrap().peer(), &seen),
                }
            }
        }
    }
}

#[tokio::test]
async fn real_built_in_node_starts() {
    if std::env::var("ORBIST_TAILNET").as_deref() != Ok("1") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("orbist-embedded-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let auth_key = std::env::var("TS_AUTH_KEY").ok();
    let joined = auth_key.is_some();
    let result = EmbeddedNode::start(EmbeddedConfig {
        key_file: dir.join("tailscale.json"),
        auth_key,
        hostname: Some("orbist-test".to_owned()),
        port: 4100,
    })
    .await;
    match result {
        Ok(node) => assert!(joined && !node.local_identity().tailnet_id.0.is_empty()),
        Err(NetError::Unauthorized(url)) => assert!(!joined && url.starts_with("https://")),
        Err(error) => panic!("{error}"),
    }
    std::fs::remove_dir_all(&dir).ok();
}
