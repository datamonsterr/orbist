#![allow(clippy::unwrap_used, clippy::panic)]

use std::{net::SocketAddr, sync::Arc, time::Duration};

use orbist_net::{
    AddressBook, Connection, DeviceKey, Direct, KeyedTransport, NetError, PathKind, Roster, Route,
    SshTunnel, Transport,
};
use orbist_protocol::{Envelope, Message, NodeKey, PeerIdentity, Refusal, TailnetId};
use russh::{
    keys::{Algorithm, HashAlg, PrivateKey, PublicKey},
    server,
};
use tokio::net::{TcpListener, TcpStream};

fn identity(name: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId("team".to_owned()),
        device_name: name.to_owned(),
    }
}

fn loopback() -> SocketAddr {
    ([127, 0, 0, 1], 0).into()
}

async fn device<R: Route>(
    route: R,
    name: &str,
    key: DeviceKey,
    roster: Roster,
) -> KeyedTransport<R> {
    KeyedTransport::bind(route, identity(name), key, roster, loopback())
        .await
        .unwrap()
}

fn paired() -> (DeviceKey, DeviceKey, Roster, Roster) {
    let [home, worker] = [
        DeviceKey::generate().unwrap(),
        DeviceKey::generate().unwrap(),
    ];
    let [home_roster, worker_roster] = [Roster::default(), Roster::default()];
    home_roster.trust(worker.fingerprint().unwrap(), identity("worker"));
    worker_roster.trust(home.fingerprint().unwrap(), identity("home"));
    (home, worker, home_roster, worker_roster)
}

fn echo<R: Route + 'static>(transport: KeyedTransport<R>) -> SocketAddr {
    let address = transport.local_address();
    tokio::spawn(async move {
        loop {
            if let Ok(mut connection) = transport.accept().await {
                tokio::spawn(async move {
                    while let Ok(frame) = connection.receive().await {
                        if connection.send(frame).await.is_err() {
                            break;
                        }
                    }
                });
            }
        }
    });
    address
}

async fn round_trip<R: Route>(transport: &KeyedTransport<R>, address: SocketAddr) {
    let mut connection = transport.connect(address, &identity("home")).await.unwrap();
    assert_eq!(connection.peer(), &identity("home"));
    for frame in [b"first".to_vec(), vec![7; 300_000]] {
        connection.send(frame.clone()).await.unwrap();
        assert_eq!(connection.receive().await.unwrap(), frame);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lan_peer_is_known_by_its_pinned_key() {
    let (home, worker, home_roster, worker_roster) = paired();
    let address = echo(device(Direct, "home", home, home_roster).await);
    let worker = device(Direct, "worker", worker, worker_roster).await;
    round_trip(&worker, address).await;
    let mut book = AddressBook::new(Duration::from_secs(5));
    book.verify(
        &worker,
        PathKind::Lan,
        address,
        &identity("home"),
        &[PathKind::Lan],
    )
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_impostor_at_the_address_is_refused() {
    let (_, worker, home_roster, worker_roster) = paired();
    let impostor = DeviceKey::generate().unwrap();
    let address = echo(device(Direct, "home", impostor, home_roster).await);
    let worker = device(Direct, "worker", worker, worker_roster).await;
    assert!(matches!(
        worker.connect(address, &identity("home")).await,
        Err(NetError::UnknownPeer(_))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_known_key_answering_for_another_device_is_refused() {
    let (home, worker, home_roster, worker_roster) = paired();
    let address = echo(device(Direct, "home", home, home_roster).await);
    let worker = device(Direct, "worker", worker, worker_roster).await;
    assert!(matches!(
        worker.connect(address, &identity("elsewhere")).await,
        Err(NetError::IdentityMismatch { .. })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_is_not_accepted_and_a_forgotten_device_loses_access() {
    let (home, worker, home_roster, worker_roster) = paired();
    let fingerprint = worker.fingerprint().unwrap();
    let home = device(Direct, "home", home, home_roster.clone()).await;
    let address = home.local_address();
    let worker = device(Direct, "worker", worker, worker_roster).await;
    home_roster.forget(&fingerprint);
    let (accepted, _) = tokio::join!(home.accept(), async {
        let mut connection = worker.connect(address, &identity("home")).await.unwrap();
        connection.receive().await
    });
    assert!(matches!(accepted, Err(NetError::Unpinned { .. })));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_caller_does_not_block_the_listener_forever() {
    let (home, _, home_roster, _) = paired();
    let home = device(Direct, "home", home, home_roster)
        .await
        .patient_for(Duration::from_millis(100));
    let _silent = TcpStream::connect(home.local_address()).await.unwrap();
    assert!(matches!(home.accept().await, Err(NetError::TimedOut)));
}

#[test]
fn a_device_key_survives_a_restart() {
    let key = DeviceKey::generate().unwrap();
    let restored = DeviceKey::from_der(key.certificate().to_vec(), key.secret().to_vec());
    assert_eq!(restored.fingerprint().unwrap(), key.fingerprint().unwrap());
}

struct Forwarding {
    authorized: PublicKey,
}

impl server::Handler for Forwarding {
    type Error = russh::Error;

    fn auth_publickey(
        &mut self,
        _user: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> impl Future<Output = Result<server::Auth, Self::Error>> + Send {
        let known = key.public_key.key_data() == self.authorized.key_data();
        std::future::ready(Ok(if known {
            server::Auth::Accept
        } else {
            server::Auth::reject()
        }))
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: russh::Channel<server::Msg>,
        host: &str,
        port: u32,
        _originator: &str,
        _originator_port: u32,
        reply: server::ChannelOpenHandle,
        _session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let target = TcpStream::connect((host, u16::try_from(port).unwrap())).await?;
        reply.accept().await;
        tokio::spawn(async move {
            let (mut channel, mut target) = (channel.into_stream(), target);
            drop(tokio::io::copy_bidirectional(&mut channel, &mut target).await);
        });
        Ok(())
    }
}

fn ssh_key() -> PrivateKey {
    PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()
}

fn print_of(key: &PrivateKey) -> String {
    key.public_key().fingerprint(HashAlg::Sha256).to_string()
}

async fn ssh_server(host: PrivateKey, authorized: PublicKey) -> SocketAddr {
    let listener = TcpListener::bind(loopback()).await.unwrap();
    let address = listener.local_addr().unwrap();
    let config = Arc::new(server::Config {
        keys: vec![host],
        auth_rejection_time: Duration::ZERO,
        ..server::Config::default()
    });
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let handler = Forwarding {
                authorized: authorized.clone(),
            };
            let config = Arc::clone(&config);
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(config, stream, handler).await {
                    drop(session.await);
                }
            });
        }
    });
    address
}

#[tokio::test(flavor = "multi_thread")]
async fn an_authorized_ssh_tunnel_reaches_the_pinned_device() {
    let (home, worker, home_roster, worker_roster) = paired();
    let address = echo(device(Direct, "home", home, home_roster).await);
    let [host, client] = [ssh_key(), ssh_key()];
    let print = print_of(&host);
    let ssh = ssh_server(host, client.public_key().clone()).await;
    let route = SshTunnel::new(ssh, "operator", client, print);
    let worker = device(route, "worker", worker, worker_roster).await;
    round_trip(&worker, address).await;
    let mut book = AddressBook::new(Duration::from_secs(5));
    book.verify(
        &worker,
        PathKind::Ssh,
        address,
        &identity("home"),
        &[PathKind::Ssh],
    )
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unpinned_ssh_host_or_unauthorized_client_is_refused() {
    let [host, client] = [ssh_key(), ssh_key()];
    let print = print_of(&host);
    let ssh = ssh_server(host, client.public_key().clone()).await;
    for route in [
        SshTunnel::new(ssh, "operator", client, print_of(&ssh_key())),
        SshTunnel::new(ssh, "operator", ssh_key(), print),
    ] {
        let (_, worker, _, worker_roster) = paired();
        let worker = device(route, "worker", worker, worker_roster).await;
        assert!(matches!(
            worker.connect(loopback(), &identity("home")).await,
            Err(NetError::Ssh(_))
        ));
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_local_sshd_carries_the_tunnel() {
    use std::{fs, path::Path, process::Command};

    let sshd = Path::new("/usr/sbin/sshd");
    let Ok(user) = std::env::var("USER") else {
        return;
    };
    if !sshd.exists() {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    for name in ["host", "client"] {
        let made = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(folder.path().join(name))
            .status()
            .unwrap();
        assert!(made.success());
    }
    let port = std::net::TcpListener::bind(loopback())
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let directory = folder.path().display();
    let config = folder.path().join("sshd_config");
    fs::write(
        &config,
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {directory}/host\n\
             AuthorizedKeysFile {directory}/client.pub\nStrictModes no\nUsePAM no\n\
             PasswordAuthentication no\nPidFile {directory}/sshd.pid\n"
        ),
    )
    .unwrap();
    let mut server = tokio::process::Command::new(sshd)
        .args(["-D", "-e", "-f"])
        .arg(&config)
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let ssh: SocketAddr = ([127, 0, 0, 1], port).into();
    while TcpStream::connect(ssh).await.is_err() {
        assert!(server.try_wait().unwrap().is_none(), "sshd did not start");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let host = russh::keys::load_secret_key(folder.path().join("host"), None).unwrap();
    let client = russh::keys::load_secret_key(folder.path().join("client"), None).unwrap();
    let (home, worker, home_roster, worker_roster) = paired();
    let address = echo(device(Direct, "home", home, home_roster).await);
    let route = SshTunnel::new(ssh, &user, client, print_of(&host));
    let worker = device(route, "worker", worker, worker_roster).await;
    round_trip(&worker, address).await;
    server.kill().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_stranger_is_told_why_before_the_connection_closes() {
    let (home, worker, home_roster, worker_roster) = paired();
    let fingerprint = worker.fingerprint().unwrap();
    home_roster.forget(&fingerprint);
    let home = device(Direct, "home", home, home_roster).await;
    let address = home.local_address();
    let worker = device(Direct, "worker", worker, worker_roster).await;
    let (accepted, told) = tokio::join!(home.accept(), async {
        let mut connection = worker.connect(address, &identity("home")).await.unwrap();
        connection.receive().await.unwrap()
    });
    let Some(error @ NetError::Unpinned { .. }) = accepted.err() else {
        panic!("the stranger was not refused as unpinned");
    };
    let NetError::Unpinned {
        key: Some(ref key),
        name: Some(ref name),
        ..
    } = error
    else {
        panic!("the refusal lacks the key start or name");
    };
    assert!(fingerprint.starts_with(key));
    assert_eq!(name, "worker");
    assert!(error.to_string().starts_with("worker at "), "{error}");
    assert_eq!(
        Envelope::decode(&told).unwrap().message,
        Message::Refused {
            reason: Refusal::NotEnrolled,
            detail: None,
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_sends_no_reason_still_reads_as_connection_closed() {
    let (home, worker, home_roster, worker_roster) = paired();
    let fingerprint = worker.fingerprint().unwrap();
    home_roster.forget(&fingerprint);
    let home = device(Direct, "home", home, home_roster).await;
    let raw = TcpListener::bind(loopback()).await.unwrap();
    let address = raw.local_addr().unwrap();
    let worker = device(Direct, "worker", worker, worker_roster).await;
    let (accepted, received) = tokio::join!(
        async {
            let (stream, peer) = raw.accept().await.unwrap();
            home.accept_stream(Box::new(stream), peer).await
        },
        async {
            let mut connection = worker.connect(address, &identity("home")).await.unwrap();
            connection.receive().await
        }
    );
    assert!(matches!(accepted, Err(NetError::Unpinned { .. })));
    let error = received.unwrap_err();
    assert!(matches!(error, NetError::Closed), "{error:?}");
    assert_eq!(error.to_string(), "connection closed");
}
