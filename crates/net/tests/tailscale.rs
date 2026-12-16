#![allow(clippy::unwrap_used, clippy::panic)]

use std::net::SocketAddr;
#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
use orbist_net::LocalApiError;
use orbist_net::{
    Connection, LocalApi, NetError, SystemNode, TailnetNode, TailscaleTransport, Transport,
};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use tokio::net::{TcpListener, TcpStream};
#[cfg(unix)]
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
};

#[cfg(unix)]
fn serve_local_api(name: &str, status: &'static str, body: &'static str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("orbist-{name}-{}.sock", std::process::id()));
    std::fs::remove_file(&path).ok();
    let listener = UnixListener::bind(&path).unwrap();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            let _ = stream.read(&mut request).await.unwrap();
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    path
}

#[cfg(unix)]
#[tokio::test]
async fn a_hung_daemon_times_out_and_the_connection_is_released() {
    let path = std::env::temp_dir().join(format!("orbist-hung-{}.sock", std::process::id()));
    std::fs::remove_file(&path).ok();
    let listener = UnixListener::bind(&path).unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 1024];
        loop {
            if stream.read(&mut buffer).await.unwrap() == 0 {
                return;
            }
        }
    });
    let api = LocalApi::new(path);
    let result = tokio::time::timeout(std::time::Duration::from_millis(200), api.status()).await;
    assert!(result.is_err());
    tokio::time::timeout(std::time::Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap();
}

fn identity(name: &str, tailnet: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId(tailnet.into()),
        device_name: name.into(),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn whois_yields_the_stable_node_tailnet_and_device_name() {
    let socket = serve_local_api(
        "whois",
        "200 OK",
        r#"{"Node":{"StableID":"nStable","Name":"dat-1.acme.ts.net.","New":1},"UserProfile":{}}"#,
    );
    let peer = LocalApi::new(socket)
        .whois(SocketAddr::from(([100, 64, 0, 2], 1)))
        .await
        .unwrap();
    assert_eq!(
        peer,
        PeerIdentity {
            node_key: NodeKey("nStable".into()),
            tailnet_id: TailnetId("acme.ts.net".into()),
            device_name: "dat-1".into(),
        }
    );
}

#[cfg(unix)]
#[tokio::test]
async fn whois_without_a_tailnet_id_fails_closed() {
    let socket = serve_local_api(
        "no-tailnet",
        "200 OK",
        r#"{"Node":{"StableID":"nStable","Name":"dat-1"}}"#,
    );
    let result = LocalApi::new(socket)
        .whois(SocketAddr::from(([100, 64, 0, 2], 1)))
        .await;
    assert!(matches!(result, Err(LocalApiError::NoTailnet)));
}

#[cfg(unix)]
#[tokio::test]
async fn whois_for_an_unknown_address_reports_the_status() {
    let socket = serve_local_api("unknown", "404 Not Found", "no match");
    let result = LocalApi::new(socket)
        .whois(SocketAddr::from(([10, 0, 0, 1], 1)))
        .await;
    assert!(matches!(result, Err(LocalApiError::Status(404))));
}

#[cfg(unix)]
#[tokio::test]
async fn status_reads_this_device_address_and_identity() {
    let socket = serve_local_api(
        "status-ok",
        "200 OK",
        r#"{"Self":{"ID":"nSelf","DNSName":"desk.acme.ts.net.","TailscaleIPs":["100.64.0.9"]}}"#,
    );
    let status = LocalApi::new(socket).status().await.unwrap();
    assert_eq!(status.address, std::net::IpAddr::from([100, 64, 0, 9]));
    assert_eq!(
        status.identity,
        PeerIdentity {
            node_key: NodeKey("nSelf".into()),
            tailnet_id: TailnetId("acme.ts.net".into()),
            device_name: "desk".into(),
        }
    );
}

#[cfg(unix)]
#[tokio::test]
async fn status_without_addresses_reports_no_address() {
    let socket = serve_local_api(
        "status-empty",
        "200 OK",
        r#"{"Self":{"ID":"","DNSName":"","TailscaleIPs":[]}}"#,
    );
    let result = LocalApi::new(socket).status().await;
    assert!(matches!(result, Err(LocalApiError::NoAddress)));
}

struct LoopbackNode {
    identity: PeerIdentity,
    remote: PeerIdentity,
    listener: TcpListener,
}

impl LoopbackNode {
    async fn start(identity: PeerIdentity, remote: PeerIdentity) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        Self {
            identity,
            remote,
            listener,
        }
    }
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

#[tokio::test]
async fn tailscale_transport_pins_identity_and_frames_streams() {
    let home_identity = identity("home", "acme");
    let worker_identity = identity("worker", "acme");
    let home = TailscaleTransport::new(
        LoopbackNode::start(home_identity.clone(), worker_identity.clone()).await,
    );
    let worker =
        TailscaleTransport::new(LoopbackNode::start(worker_identity, home_identity.clone()).await);

    let mut dialed = worker
        .connect(home.local_address(), &home_identity)
        .await
        .unwrap();
    let mut accepted = home.accept().await.unwrap();
    dialed.send(vec![7; 100_000]).await.unwrap();
    assert_eq!(accepted.receive().await.unwrap(), vec![7; 100_000]);
    assert!(matches!(
        dialed.send(vec![0; 2 << 20]).await,
        Err(NetError::FrameTooLarge(_))
    ));
    drop(dialed);
    assert!(matches!(accepted.receive().await, Err(NetError::Closed)));

    assert!(matches!(
        worker
            .connect(home.local_address(), &identity("other", "acme"))
            .await,
        Err(NetError::IdentityMismatch { .. })
    ));
}

#[tokio::test]
async fn real_tailscaled_resolves_this_device() {
    if std::env::var("ORBIST_TAILNET").as_deref() != Ok("1") {
        return;
    }
    let api = LocalApi::system();
    let node = SystemNode::bind(api.clone(), 0).await.unwrap();
    let by_address = api.whois(node.local_address()).await.unwrap();
    assert_eq!(&by_address, node.local_identity());
}
