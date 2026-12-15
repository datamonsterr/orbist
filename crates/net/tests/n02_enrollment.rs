#![allow(clippy::unwrap_used, clippy::panic)]

use std::net::SocketAddr;

use orbist_fleet::{Coordinator, Device, SessionError, exchange};
use orbist_net::{Connection, MemoryNetwork, NetError, Transport, embedded_identity};
use orbist_protocol::{
    Advertisement, DeviceKey, Message, PeerIdentity, ProtocolVersion, Refusal, Role, Timestamp,
    Transcript,
};

fn identity(id: &str) -> PeerIdentity {
    embedded_identity(id, id, Some("acme.ts.net")).unwrap()
}

fn address(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

#[tokio::test]
async fn verify_home_first() {
    let network = MemoryNetwork::new();
    let worker = network.bind(identity("box"), address(2));
    let mut home = Coordinator::new(identity("home"), address(1));
    let mut device = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
    device.accept_offer(
        home.issue_offer("box", Role::Worker, Timestamp(10))
            .unwrap(),
    );
    for enrolled in [false, true] {
        if enrolled {
            let server = network.bind(identity("home"), address(1));
            exchange(&mut home, &server, &mut device, &worker, Timestamp(1))
                .await
                .unwrap();
        }
        let impostor = network.bind(identity("impostor"), address(1));
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(2), device.sync(&worker))
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            Err(SessionError::Net(NetError::IdentityMismatch { .. }))
        ));
        let mut connection = impostor.accept().await.unwrap();
        assert!(matches!(connection.receive().await, Err(NetError::Closed)));
    }
}

#[tokio::test]
async fn verify_fresh_signature() {
    let network = MemoryNetwork::new();
    let server = network.bind(identity("home"), address(1));
    let worker = network.bind(identity("box"), address(2));
    let mut home = Coordinator::new(identity("home"), address(1));
    let key = DeviceKey::generate().unwrap();
    let mut device = Device::new(DeviceKey::from_secret(&key.secret()), Role::Worker);
    device.accept_offer(
        home.issue_offer("box", Role::Worker, Timestamp(10))
            .unwrap(),
    );
    exchange(&mut home, &server, &mut device, &worker, Timestamp(1))
        .await
        .unwrap();
    let peer = worker.local_identity();
    let hello = |key: &DeviceKey, challenge: Message| {
        let Message::Challenge { nonce } = challenge else {
            panic!()
        };
        Message::Hello {
            role: Role::Worker,
            advertisement: Advertisement::new(ProtocolVersion::CURRENT, &["heartbeat"]),
            proof: key
                .prove(&Transcript {
                    nonce: &nonce,
                    identity: peer,
                    role: Role::Worker,
                })
                .unwrap(),
        }
    };
    let mut first = home.open(peer.clone()).unwrap();
    let answer = hello(&key, first.challenge());
    assert!(matches!(
        home.receive(&mut first, answer.clone(), Timestamp(2)),
        Ok(Message::Welcome { .. })
    ));
    let mut replay = home.open(peer.clone()).unwrap();
    assert_ne!(first.challenge(), replay.challenge());
    assert_eq!(
        home.receive(&mut replay, answer, Timestamp(3)),
        Err(Refusal::InvalidProof)
    );
    let mut swapped = home.open(peer.clone()).unwrap();
    let forged = hello(&DeviceKey::generate().unwrap(), swapped.challenge());
    assert_eq!(
        home.receive(&mut swapped, forged, Timestamp(4)),
        Err(Refusal::InvalidProof)
    );
    exchange(&mut home, &server, &mut device, &worker, Timestamp(5))
        .await
        .unwrap();
}

#[cfg(unix)]
use orbist_net::{LocalApi, LocalApiError, SystemNode, TailscaleTransport};
#[cfg(unix)]
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UnixListener},
};

#[cfg(unix)]
const STATUS: &str =
    r#"{"Self":{"ID":"box","DNSName":"box.acme.ts.net.","TailscaleIPs":["127.0.0.1"]}}"#;
#[cfg(unix)]
const HOME: &str = r#"{"Node":{"StableID":"home","Name":"home.acme.ts.net.","Key":"nodekey:old"}}"#;
#[cfg(unix)]
const OTHER: &str =
    r#"{"Node":{"StableID":"other","Name":"desk.acme.ts.net.","Key":"nodekey:new"}}"#;

#[cfg(unix)]
async fn reply(listener: &UnixListener, body: &str) {
    let (mut stream, _) = listener.accept().await.unwrap();
    let mut request = [0; 1024];
    assert!(stream.read(&mut request).await.unwrap() > 0);
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await.unwrap();
}

#[cfg(unix)]
async fn system(
    socket: &std::path::Path,
) -> (UnixListener, TailscaleTransport<SystemNode>, TcpListener) {
    let listener = UnixListener::bind(socket).unwrap();
    let (node, ()) = tokio::join!(
        SystemNode::bind(LocalApi::new(socket.into()), 0),
        reply(&listener, STATUS)
    );
    let remote = TcpListener::bind(address(0)).await.unwrap();
    (listener, TailscaleTransport::new(node.unwrap()), remote)
}

#[cfg(unix)]
#[tokio::test]
async fn require_stable_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, transport, remote) = system(&dir.path().join("daemon")).await;
    let addr = remote.local_addr().unwrap();
    let original = identity("home");
    let (prior, ()) = tokio::join!(transport.connect(addr, &original), reply(&listener, HOME));
    let pinned = prior.unwrap().peer().clone();
    let renamed = r#"{"Node":{"StableID":"home","Name":"desk.acme.ts.net.","Key":"nodekey:new"}}"#;
    let (rotated, ()) = tokio::join!(transport.connect(addr, &pinned), reply(&listener, renamed));
    assert_eq!(rotated.unwrap().peer().device_name, "desk");
    let (changed, ()) = tokio::join!(transport.connect(addr, &pinned), reply(&listener, OTHER));
    assert!(matches!(changed, Err(NetError::IdentityMismatch { .. })));
}

#[cfg(unix)]
#[tokio::test]
async fn require_tailnet_id() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon");
    let (listener, transport, remote) = system(&socket).await;
    let bare = r#"{"Self":{"ID":"box","DNSName":"box.","HostName":"box.acme.ts.net","TailscaleIPs":["127.0.0.1"]}}"#;
    let (status, ()) = tokio::join!(
        SystemNode::bind(LocalApi::new(socket), 0),
        reply(&listener, bare)
    );
    assert!(matches!(
        status,
        Err(NetError::LocalApi(LocalApiError::NoTailnet))
    ));
    let spoof = r#"{"Node":{"StableID":"home","Name":"home","DisplayName":"home.acme.ts.net"}}"#;
    let pinned = identity("home");
    let (connection, ()) = tokio::join!(
        transport.connect(remote.local_addr().unwrap(), &pinned),
        reply(&listener, spoof)
    );
    assert!(matches!(
        connection,
        Err(NetError::LocalApi(LocalApiError::NoTailnet))
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn handle_daemon_loss() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon");
    let (listener, transport, remote) = system(&socket).await;
    let addr = remote.local_addr().unwrap();
    let pin = identity("home");
    let (initial, ()) = tokio::join!(transport.connect(addr, &pin), reply(&listener, HOME));
    drop(initial.unwrap());
    drop(remote.accept().await.unwrap());
    drop(listener);
    std::fs::remove_file(&socket).unwrap();
    assert!(matches!(
        transport.connect(addr, &pin).await,
        Err(NetError::LocalApi(LocalApiError::Io(_)))
    ));
    let (mut stream, _) = remote.accept().await.unwrap();
    assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
    let listener = UnixListener::bind(socket).unwrap();
    let (untrusted, ()) = tokio::join!(transport.connect(addr, &pin), reply(&listener, OTHER));
    assert!(matches!(untrusted, Err(NetError::IdentityMismatch { .. })));
    let (restored, ()) = tokio::join!(transport.connect(addr, &pin), reply(&listener, HOME));
    assert_eq!(restored.unwrap().peer(), &pin);
}
