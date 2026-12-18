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
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};

#[cfg(unix)]
fn serve_local_api(
    name: &str,
    status: &'static str,
    body: &str,
    expected: &'static str,
) -> PathBuf {
    let body = body.to_owned();
    let path = std::env::temp_dir().join(format!("orbist-{name}-{}.sock", std::process::id()));
    std::fs::remove_file(&path).ok();
    let listener = UnixListener::bind(&path).unwrap();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut request)
                .await
                .unwrap();
            assert!(request.starts_with(expected), "{request}");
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
        "GET /localapi/v0/whois?",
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
        "GET /localapi/v0/whois?",
    );
    let result = LocalApi::new(socket)
        .whois(SocketAddr::from(([100, 64, 0, 2], 1)))
        .await;
    assert!(matches!(result, Err(LocalApiError::NoTailnet)));
}

#[cfg(unix)]
#[tokio::test]
async fn whois_for_an_unknown_address_reports_the_status() {
    let socket = serve_local_api(
        "unknown",
        "404 Not Found",
        "no match",
        "GET /localapi/v0/whois?",
    );
    let result = LocalApi::new(socket)
        .whois(SocketAddr::from(([10, 0, 0, 1], 1)))
        .await;
    assert!(matches!(result, Err(LocalApiError::Status(404))));
}

#[cfg(unix)]
fn status_reply() -> serde_json::Value {
    serde_json::json!({
        "Version": "1.106.5", "TUN": true, "BackendState": "Running",
        "HaveNodeKey": true, "AuthURL": "", "TailscaleIPs": ["100.64.0.9"],
        "Self": {"ID":"nSelf","DNSName":"desk.acme.ts.net.","TailscaleIPs":["100.64.0.9"]},
        "Health": [], "MagicDNSSuffix": "acme.ts.net",
        "CurrentTailnet": {"Name":"acme","MagicDNSSuffix":"acme.ts.net","MagicDNSEnabled":true},
        "CertDomains": null, "ExtraRecords": null, "Peer": null,
        "User": {"42":{"ID":42,"LoginName":"sky@example.org","DisplayName":"Sky"}},
        "ClientVersion": {"RunningLatest":true}
    })
}

#[cfg(unix)]
fn status_api(name: &str, body: &serde_json::Value) -> LocalApi {
    LocalApi::new(serve_local_api(
        name,
        "200 OK",
        &body.to_string(),
        "GET /localapi/v0/status?peers=false ",
    ))
}

#[cfg(unix)]
#[tokio::test]
async fn status_accepts_null_missing_and_empty_peer_maps() {
    let mut missing = status_reply();
    missing.as_object_mut().unwrap().remove("Peer");
    let mut empty = status_reply();
    empty["Peer"] = serde_json::json!({});
    for reply in [status_reply(), missing, empty] {
        let status = status_api("map", &reply).status().await.unwrap();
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
}

#[cfg(unix)]
#[tokio::test]
async fn status_without_addresses_reports_no_address() {
    let mut missing = status_reply();
    missing["Self"]
        .as_object_mut()
        .unwrap()
        .remove("TailscaleIPs");
    let mut null = status_reply();
    null["Self"]["TailscaleIPs"] = serde_json::Value::Null;
    let mut empty = status_reply();
    empty["Self"] = serde_json::json!({"ID":"","DNSName":"","TailscaleIPs":[]});
    for reply in [null, missing, empty] {
        assert!(matches!(
            status_api("ips", &reply).status().await,
            Err(LocalApiError::NoAddress)
        ));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn status_rejects_wrong_collection_types() {
    let mut bad_map = status_reply();
    bad_map["Peer"] = serde_json::json!(false);
    let mut bad_ips = status_reply();
    bad_ips["Peer"] = serde_json::json!({});
    bad_ips["Self"]["TailscaleIPs"] = serde_json::json!("100.64.0.9");
    for reply in [bad_map, bad_ips] {
        assert!(matches!(
            status_api("type", &reply).status().await,
            Err(LocalApiError::Decode(_))
        ));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn peers_skip_addressless_and_malformed_nodes() {
    let mut reply = status_reply();
    reply["Peer"] = serde_json::json!({
        "nodekey:a":{"ID":"nA","DNSName":"a.acme.ts.net.","TailscaleIPs":["100.64.0.1"]},
        "nodekey:b":{"ID":"nB","DNSName":"b.acme.ts.net.","TailscaleIPs":null},
        "nodekey:c":{"ID":"nC","DNSName":"c.acme.ts.net.","TailscaleIPs":["bad-ip"]},
        "nodekey:d":{"ID":"nD","DNSName":"d.acme.ts.net.","TailscaleIPs":["100.64.0.4"]}
    });
    let socket = serve_local_api(
        "peers",
        "200 OK",
        &reply.to_string(),
        "GET /localapi/v0/status?peers=true ",
    );
    let peers = LocalApi::new(socket).peers().await.unwrap();
    assert_eq!(
        peers
            .iter()
            .map(|peer| peer.identity.device_name.as_str())
            .collect::<Vec<_>>(),
        ["a", "d"]
    );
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
