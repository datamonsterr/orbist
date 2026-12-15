#![allow(clippy::unwrap_used, clippy::panic)]

use std::{net::SocketAddr, time::Duration};

use orbist_net::{Connection, MemoryNetwork, MemoryTransport, NetError, Transport};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use tokio::time::{Instant, timeout};

fn identity(name: &str, tailnet: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId(tailnet.into()),
        device_name: name.into(),
    }
}

fn address(last: u8) -> SocketAddr {
    SocketAddr::from(([100, 64, 0, last], 4100))
}

fn pair(network: &MemoryNetwork) -> (MemoryTransport, MemoryTransport) {
    (
        network.bind(identity("home", "acme"), address(1)),
        network.bind(identity("worker", "acme"), address(2)),
    )
}

#[tokio::test]
async fn pinned_identity_connects_and_carries_frames() {
    let network = MemoryNetwork::new();
    let (home, worker) = pair(&network);
    let mut dialed = worker
        .connect(address(1), home.local_identity())
        .await
        .unwrap();
    let mut accepted = home.accept().await.unwrap();
    assert_eq!(accepted.peer(), worker.local_identity());
    dialed.send(b"hello".to_vec()).await.unwrap();
    assert_eq!(accepted.receive().await.unwrap(), b"hello");
}

#[tokio::test]
async fn correct_address_with_wrong_identity_is_rejected() {
    let network = MemoryNetwork::new();
    let (home, worker) = pair(&network);
    let _impostor = network.bind(identity("impostor", "acme"), address(1));
    assert!(matches!(
        worker.connect(address(1), home.local_identity()).await,
        Err(NetError::IdentityMismatch { .. })
    ));
}

#[tokio::test]
async fn same_node_on_another_tailnet_is_rejected() {
    let network = MemoryNetwork::new();
    let (home, worker) = pair(&network);
    let _moved = network.bind(identity("home", "other"), address(1));
    assert!(matches!(
        worker.connect(address(1), home.local_identity()).await,
        Err(NetError::ForeignTailnet { .. })
    ));
}

#[tokio::test]
async fn partition_blocks_both_directions_until_healed() {
    let network = MemoryNetwork::new();
    let (home, worker) = pair(&network);
    let home_identity = home.local_identity().clone();
    let mut dialed = worker.connect(address(1), &home_identity).await.unwrap();
    let mut accepted = home.accept().await.unwrap();
    network.partition(&home_identity.node_key, &worker.local_identity().node_key);
    assert!(matches!(
        dialed.send(vec![1]).await,
        Err(NetError::Unreachable(_))
    ));
    assert!(matches!(
        accepted.send(vec![1]).await,
        Err(NetError::Unreachable(_))
    ));
    assert!(worker.connect(address(1), &home_identity).await.is_err());
    network.heal(&home_identity.node_key, &worker.local_identity().node_key);
    assert!(worker.connect(address(1), &home_identity).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn delayed_frames_arrive_late_and_dropped_frames_never() {
    let network = MemoryNetwork::new();
    let (home, worker) = pair(&network);
    let mut dialed = worker
        .connect(address(1), home.local_identity())
        .await
        .unwrap();
    let mut accepted = home.accept().await.unwrap();
    let from = &worker.local_identity().node_key;
    let to = &home.local_identity().node_key;

    network.delay(from, to, Duration::from_secs(3));
    let start = Instant::now();
    dialed.send(vec![1]).await.unwrap();
    assert_eq!(accepted.receive().await.unwrap(), vec![1]);
    assert_eq!(start.elapsed(), Duration::from_secs(3));

    network.delay(from, to, Duration::ZERO);
    network.drop_frames(from, to, 1);
    dialed.send(vec![2]).await.unwrap();
    dialed.send(vec![3]).await.unwrap();
    assert_eq!(accepted.receive().await.unwrap(), vec![3]);
    assert!(
        timeout(Duration::from_secs(1), accepted.receive())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn stopped_node_is_unreachable() {
    let network = MemoryNetwork::new();
    let (home, worker) = pair(&network);
    network.set_running(&home.local_identity().node_key, false);
    assert!(matches!(
        worker.connect(address(1), home.local_identity()).await,
        Err(NetError::Unreachable(_))
    ));
}
