#![allow(clippy::unwrap_used, clippy::panic)]

use std::{net::SocketAddr, time::Duration};

use orbist_net::{
    AddressBook, Connection, MemoryNetwork, MemoryTransport, NetError, PathKind, Transport,
};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};

fn identity(name: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId("acme".into()),
        device_name: name.into(),
    }
}

fn address(last: u8) -> SocketAddr {
    SocketAddr::from(([10, 0, 0, last], 4100))
}

fn answering(transport: MemoryTransport) {
    tokio::spawn(async move {
        while let Ok(mut connection) = transport.accept().await {
            if let Ok(probe) = connection.receive().await {
                connection.send(probe).await.ok();
                connection.receive().await.ok();
            }
        }
    });
}

#[tokio::test(start_paused = true)]
async fn verify_lan_ssh() {
    let network = MemoryNetwork::new();
    let home = identity("home");
    let view = network.bind(identity("view"), address(9));
    answering(network.bind(home.clone(), address(1)));
    answering(network.bind(home.clone(), address(2)));
    let paths = [(PathKind::Lan, address(1)), (PathKind::Ssh, address(2))];
    let mut book = AddressBook::new(Duration::from_secs(5));

    for (kind, at) in paths {
        book.verify(&view, kind, at, &home, &[PathKind::Lan, PathKind::Ssh])
            .await
            .unwrap();
    }
    assert_eq!(
        book.reachable(&home.node_key, &[PathKind::Lan, PathKind::Ssh]),
        paths
    );

    assert!(matches!(
        book.verify(&view, PathKind::Ssh, address(2), &home, &[PathKind::Lan])
            .await,
        Err(NetError::PathNotAllowed(PathKind::Ssh))
    ));
    assert_eq!(book.reachable(&home.node_key, &[PathKind::Lan]), [paths[0]]);
    assert_eq!(
        book.reachable(&home.node_key, &[PathKind::Lan, PathKind::Ssh]),
        [paths[0]]
    );
}

#[tokio::test(start_paused = true)]
async fn reject_address_reuse() {
    let network = MemoryNetwork::new();
    let home = identity("home");
    let view = network.bind(identity("view"), address(9));
    let allowed = [PathKind::Lan];
    let mut book = AddressBook::new(Duration::from_secs(5));

    answering(network.bind(identity("impostor"), address(1)));
    assert!(matches!(
        book.verify(&view, PathKind::Lan, address(1), &home, &allowed)
            .await,
        Err(NetError::IdentityMismatch { .. })
    ));
    let silent = network.bind(home.clone(), address(2));
    assert!(matches!(
        book.verify(&view, PathKind::Lan, address(2), &home, &allowed)
            .await,
        Err(NetError::TimedOut)
    ));
    drop(silent);
    assert_eq!(book.reachable(&home.node_key, &allowed), []);

    answering(network.bind(home.clone(), address(3)));
    book.verify(&view, PathKind::Lan, address(3), &home, &allowed)
        .await
        .unwrap();
    assert_eq!(
        book.reachable(&home.node_key, &allowed),
        [(PathKind::Lan, address(3))]
    );
}
