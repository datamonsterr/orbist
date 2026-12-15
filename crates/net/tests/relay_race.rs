use std::{io, net::SocketAddr, sync::Arc, time::Duration};

use orbist_net::{
    Connection, DeviceKey, DialGate, Direct, KeyedTransport, NetError, RaceConfig, RelayEndpoint,
    RelayListener, RelayRoute, RelayServer, RelayTap, Roster, Route, RouteRacer, RouteTarget,
    Transport,
};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use orbist_remote::paths::{DialRank, RouteClass};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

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

fn paired() -> Result<(DeviceKey, DeviceKey, Roster, Roster), NetError> {
    let home = DeviceKey::generate()?;
    let worker = DeviceKey::generate()?;
    let home_roster = Roster::default();
    let worker_roster = Roster::default();
    home_roster.trust(worker.fingerprint()?, identity("worker"));
    worker_roster.trust(home.fingerprint()?, identity("home"));
    Ok((home, worker, home_roster, worker_roster))
}

fn spawn_echo_direct<R: Route + 'static>(
    transport: Arc<KeyedTransport<R>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Ok(mut connection) = transport.accept().await {
            tokio::spawn(async move {
                while let Ok(frame) = connection.receive().await {
                    if connection.send(frame).await.is_err() {
                        break;
                    }
                }
            });
        }
    })
}

fn spawn_echo_relay<R: Route + 'static>(
    transport: Arc<KeyedTransport<R>>,
    endpoint: RelayEndpoint,
    host_pin: String,
) -> tokio::task::JoinHandle<()> {
    let listener = RelayListener::new(endpoint, host_pin);
    tokio::spawn(async move {
        loop {
            match listener.accept_stream().await {
                Ok((stream, addr)) => {
                    let transport = Arc::clone(&transport);
                    tokio::spawn(async move {
                        if let Ok(mut connection) = transport.accept_stream(stream, addr).await {
                            while let Ok(frame) = connection.receive().await {
                                if connection.send(frame).await.is_err() {
                                    break;
                                }
                            }
                        }
                    });
                }
                Err(NetError::TimedOut) => {}
                Err(_) => break,
            }
        }
    })
}

fn fast_config() -> RaceConfig {
    RaceConfig {
        direct_head_start: Duration::from_millis(25),
        primary_head_start: Duration::from_millis(25),
        fallback_head_start: Duration::from_millis(50),
        open_timeout: Duration::from_secs(3),
        upgrade_timeout: Duration::from_millis(250),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn prefers_direct_falls_back_to_authorized_relay_and_preserves_confidentiality()
-> Result<(), Box<dyn std::error::Error>> {
    let (home_key, worker_key, home_roster, worker_roster) = paired()?;
    let home_id = identity("home");
    let home_transport = Arc::new(
        KeyedTransport::bind(Direct, home_id.clone(), home_key, home_roster, loopback()).await?,
    );
    let direct_addr = home_transport.local_address();
    let direct_task = spawn_echo_direct(Arc::clone(&home_transport));

    let tap = RelayTap::default();
    let secret_token = "secret-token-must-never-appear-on-wire".to_owned();
    let relay = RelayServer::bind_observed(
        loopback(),
        [(home_id.node_key.0.clone(), secret_token.clone())],
        tap.clone(),
    )
    .await?;
    let relay_ep = RelayEndpoint {
        address: relay.local_address(),
        token: secret_token.clone(),
        primary: true,
        enabled: true,
    };
    let relay_task = spawn_echo_relay(
        Arc::clone(&home_transport),
        relay_ep.clone(),
        home_id.node_key.0.clone(),
    );

    let worker_transport = Arc::new(
        KeyedTransport::bind(
            Direct,
            identity("worker"),
            worker_key,
            worker_roster,
            loopback(),
        )
        .await?,
    );
    let racer = RouteRacer::new(fast_config(), DialGate::default());

    let both = RouteTarget::new(vec![direct_addr]).with_relays(vec![relay_ep.clone()], true);
    let mut live_direct = racer.connect(&worker_transport, &home_id, &both).await?;
    assert_eq!(live_direct.route.class, RouteClass::DirectLan);
    live_direct.connection.send(b"direct-ping".to_vec()).await?;
    assert_eq!(live_direct.connection.receive().await?, b"direct-ping");

    let dead_port = std::net::TcpListener::bind(loopback())?.local_addr()?;
    let fallback_target =
        RouteTarget::new(vec![dead_port]).with_relays(vec![relay_ep.clone()], true);
    let mut live_relay = racer
        .connect(&worker_transport, &home_id, &fallback_target)
        .await?;
    assert_eq!(live_relay.route.class, RouteClass::PrimaryRelay);
    let payload = b"end-to-end-confidential-payload-42";
    live_relay.connection.send(payload.to_vec()).await?;
    assert_eq!(live_relay.connection.receive().await?, payload);
    assert!(!tap.is_empty());
    assert!(!tap.contains_slice(payload));
    assert!(!tap.contains_slice(secret_token.as_bytes()));

    let disabled_target = RouteTarget::new(vec![dead_port]).with_relays(vec![relay_ep], false);
    assert!(matches!(
        racer
            .connect(&worker_transport, &home_id, &disabled_target)
            .await,
        Err(NetError::RelayDisabled)
    ));

    let direct_no_relay = RouteTarget::new(vec![direct_addr]).with_relays(Vec::new(), false);
    let mut live_direct_only = racer
        .connect(&worker_transport, &home_id, &direct_no_relay)
        .await?;
    assert_eq!(live_direct_only.route.class, RouteClass::DirectLan);
    live_direct_only
        .connection
        .send(b"still-direct".to_vec())
        .await?;
    assert_eq!(
        live_direct_only.connection.receive().await?,
        b"still-direct"
    );

    direct_task.abort();
    relay_task.abort();
    Ok(())
}

fn assert_redacted_debug(endpoint: &RelayEndpoint, pin: &str, secret: &str) {
    assert!(!format!("{endpoint:?}").contains(secret));
    assert!(!format!("{:?}", RelayRoute::new(endpoint.clone(), pin.to_owned())).contains(secret));
    assert!(
        !format!("{:?}", RelayListener::new(endpoint.clone(), pin.to_owned())).contains(secret)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_unauthorized_cross_allocation_impostor_and_rogue_relay_without_leaking_token()
-> Result<(), Box<dyn std::error::Error>> {
    let (_, worker_key, home_roster, worker_roster) = paired()?;
    let home_id = identity("home");
    let other_id = identity("other");
    let impostor_key = DeviceKey::generate()?;
    let impostor_transport = Arc::new(
        KeyedTransport::bind(
            Direct,
            home_id.clone(),
            impostor_key,
            home_roster,
            loopback(),
        )
        .await?,
    );

    let relay = RelayServer::bind(loopback(), Vec::new()).await?;
    assert!(relay.tap().is_none());
    let home_alloc = relay.authorize_host(home_id.node_key.0.clone(), "good-token-home")?;
    let _other_alloc = relay.authorize_host(other_id.node_key.0.clone(), "good-token-other")?;

    let good_ep = RelayEndpoint {
        address: relay.local_address(),
        token: "good-token-home".to_owned(),
        primary: true,
        enabled: true,
    };
    let other_ep = RelayEndpoint {
        address: relay.local_address(),
        token: "good-token-other".to_owned(),
        primary: true,
        enabled: true,
    };
    let bad_ep = RelayEndpoint {
        address: relay.local_address(),
        token: "wrong-token-never-print".to_owned(),
        primary: true,
        enabled: true,
    };
    assert_redacted_debug(&bad_ep, &home_id.node_key.0, "wrong-token-never-print");

    let impostor_task = spawn_echo_relay(
        Arc::clone(&impostor_transport),
        good_ep.clone(),
        home_id.node_key.0.clone(),
    );

    let worker_transport = Arc::new(
        KeyedTransport::bind(
            Direct,
            identity("worker"),
            worker_key,
            worker_roster,
            loopback(),
        )
        .await?,
    );
    let racer = RouteRacer::new(fast_config(), DialGate::default());

    let bad_target = RouteTarget::new(Vec::new()).with_relays(vec![bad_ep], true);
    let bad_err = racer
        .connect(&worker_transport, &home_id, &bad_target)
        .await;
    assert!(matches!(bad_err, Err(NetError::Relay(_))));
    if let Err(err) = bad_err {
        assert!(!err.to_string().contains("wrong-token-never-print"));
    }

    let cross_alloc_target = RouteTarget::new(Vec::new()).with_relays(vec![other_ep.clone()], true);
    assert!(matches!(
        racer
            .connect(&worker_transport, &home_id, &cross_alloc_target)
            .await,
        Err(NetError::Relay(_))
    ));
    assert!(matches!(
        RelayListener::new(other_ep, home_id.node_key.0.clone())
            .accept_stream()
            .await,
        Err(NetError::Relay(_))
    ));

    let impostor_target = RouteTarget::new(Vec::new()).with_relays(vec![good_ep], true);
    assert!(matches!(
        racer
            .connect(&worker_transport, &home_id, &impostor_target)
            .await,
        Err(NetError::UnknownPeer(_))
    ));

    assert!(relay.revoke_allocation(home_alloc));
    assert!(matches!(
        racer
            .connect(&worker_transport, &home_id, &impostor_target)
            .await,
        Err(NetError::Relay(_))
    ));

    impostor_task.abort();
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_rogue_relay_server_and_never_sends_token_on_wire()
-> Result<(), Box<dyn std::error::Error>> {
    let home_id = identity("home");
    let rogue_listener = TcpListener::bind(loopback()).await?;
    let rogue_addr = rogue_listener.local_addr()?;
    let rogue_token = "rogue-check-secret-777";
    let rogue_task = tokio::spawn(async move {
        let Ok((mut sock, _)) = rogue_listener.accept().await else {
            return Vec::new();
        };
        let hello = "ORBRELAY/1 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n";
        sock.write_all(hello.as_bytes()).await.ok();
        let mut received = vec![0u8; 512];
        let n = sock.read(&mut received).await.unwrap_or(0);
        received.truncate(n);
        let bogus_line3 = "{\"v\":1,\"role\":\"dial\",\"pin\":\"node-home\"} BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB\n";
        sock.write_all(bogus_line3.as_bytes()).await.ok();
        received
    });
    let rogue_ep = RelayEndpoint {
        address: rogue_addr,
        token: rogue_token.to_owned(),
        primary: true,
        enabled: true,
    };
    let rogue_res = RelayRoute::new(rogue_ep, home_id.node_key.0)
        .open_stream()
        .await;
    assert!(matches!(rogue_res, Err(NetError::Relay(_))));
    let wire_bytes = rogue_task.await?;
    assert_ne!(wire_bytes, [] as [u8; 0]);
    assert!(
        !wire_bytes
            .windows(rogue_token.len())
            .any(|window| window == rogue_token.as_bytes())
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn delayed_revocation_and_wait_timeout_do_not_delete_newer_allocations()
-> Result<(), Box<dyn std::error::Error>> {
    let (home_key, worker_key, home_roster, worker_roster) = paired()?;
    let home_id = identity("home");
    let home_transport = Arc::new(
        KeyedTransport::bind(Direct, home_id.clone(), home_key, home_roster, loopback()).await?,
    );
    let worker_transport = Arc::new(
        KeyedTransport::bind(
            Direct,
            identity("worker"),
            worker_key,
            worker_roster,
            loopback(),
        )
        .await?,
    );

    let relay = RelayServer::bind(loopback(), Vec::new()).await?;
    relay.set_host_wait(Duration::from_millis(120));
    let old_alloc = relay.authorize_host(home_id.node_key.0.clone(), "token-v1")?;
    let new_alloc = relay.authorize_host(home_id.node_key.0.clone(), "token-v2")?;

    let old_ep = RelayEndpoint {
        address: relay.local_address(),
        token: "token-v1".to_owned(),
        primary: true,
        enabled: true,
    };
    let new_ep = RelayEndpoint {
        address: relay.local_address(),
        token: "token-v2".to_owned(),
        primary: true,
        enabled: true,
    };

    let expiring = RelayListener::new(old_ep, home_id.node_key.0.clone())
        .with_wait_timeout(Duration::from_millis(250));
    let expired_res = expiring.accept_stream().await;
    assert!(matches!(
        expired_res,
        Err(NetError::Relay(_) | NetError::TimedOut)
    ));
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(relay.waiting_hosts(&home_id.node_key.0), 0);

    relay.set_host_wait(Duration::from_secs(5));
    let new_relay_task = spawn_echo_relay(
        Arc::clone(&home_transport),
        new_ep.clone(),
        home_id.node_key.0.clone(),
    );
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(relay.revoke_allocation(old_alloc));
    assert!(!relay.revoke_allocation(old_alloc));

    let racer = RouteRacer::new(fast_config(), DialGate::default());
    let target = RouteTarget::new(Vec::new()).with_relays(vec![new_ep], true);
    let mut live = racer.connect(&worker_transport, &home_id, &target).await?;
    live.connection.send(b"after-old-revoked".to_vec()).await?;
    assert_eq!(live.connection.receive().await?, b"after-old-revoked");

    assert!(relay.revoke_allocation(new_alloc));
    new_relay_task.abort();
    Ok(())
}

async fn spawn_silent_listener() -> io::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind(loopback()).await?;
    let addr = listener.local_addr()?;
    let task = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });
    Ok((addr, task))
}

#[tokio::test(flavor = "multi_thread")]
async fn stalled_direct_keeps_relay_alive_and_upgrade_moves_to_direct_or_primary_relay()
-> Result<(), Box<dyn std::error::Error>> {
    let (home_key, worker_key, home_roster, worker_roster) = paired()?;
    let home_id = identity("home");
    let home_transport = Arc::new(
        KeyedTransport::bind(Direct, home_id.clone(), home_key, home_roster, loopback()).await?,
    );
    let direct_addr = home_transport.local_address();
    let direct_task = spawn_echo_direct(Arc::clone(&home_transport));
    let pin = home_id.node_key.0.clone();

    let primary_relay = RelayServer::bind(loopback(), [(pin.clone(), "tok-p".to_owned())]).await?;
    let fallback_relay = RelayServer::bind(loopback(), [(pin.clone(), "tok-f".to_owned())]).await?;
    let primary_ep = RelayEndpoint {
        address: primary_relay.local_address(),
        token: "tok-p".to_owned(),
        primary: true,
        enabled: true,
    };
    let fallback_ep = RelayEndpoint {
        address: fallback_relay.local_address(),
        token: "tok-f".to_owned(),
        primary: false,
        enabled: true,
    };
    let fallback_task = spawn_echo_relay(
        Arc::clone(&home_transport),
        fallback_ep.clone(),
        pin.clone(),
    );
    let (silent_addr, silent_task) = spawn_silent_listener().await?;

    let worker_transport = Arc::new(
        KeyedTransport::bind(
            Direct,
            identity("worker"),
            worker_key,
            worker_roster,
            loopback(),
        )
        .await?
        .patient_for(Duration::from_millis(120)),
    );
    let racer = RouteRacer::new(fast_config(), DialGate::default());

    let start_target = RouteTarget::new(Vec::new()).with_relays(vec![fallback_ep.clone()], true);
    let mut live = racer
        .connect(&worker_transport, &home_id, &start_target)
        .await?;
    assert_eq!(live.route.class, RouteClass::FallbackRelay);

    let stalled_target =
        RouteTarget::new(vec![silent_addr]).with_relays(vec![fallback_ep.clone()], true);
    assert!(
        racer
            .probe_upgrade(&worker_transport, &home_id, &live.route, &stalled_target)
            .await
            .is_none()
    );
    live.connection
        .send(b"still-alive-on-relay".to_vec())
        .await?;
    assert_eq!(live.connection.receive().await?, b"still-alive-on-relay");

    let primary_task = spawn_echo_relay(Arc::clone(&home_transport), primary_ep.clone(), pin);
    let primary_target = RouteTarget::new(vec![silent_addr])
        .with_relays(vec![primary_ep.clone(), fallback_ep.clone()], true);
    let Some(mut on_primary) = racer
        .probe_upgrade(&worker_transport, &home_id, &live.route, &primary_target)
        .await
    else {
        return Err("expected upgrade from fallback relay to primary relay".into());
    };
    assert_eq!(on_primary.route.class, RouteClass::PrimaryRelay);
    on_primary.connection.send(b"on-primary".to_vec()).await?;
    assert_eq!(on_primary.connection.receive().await?, b"on-primary");

    let direct_target =
        RouteTarget::new(vec![direct_addr]).with_relays(vec![primary_ep, fallback_ep], true);
    let Some(mut on_direct) = racer
        .probe_upgrade(
            &worker_transport,
            &home_id,
            &on_primary.route,
            &direct_target,
        )
        .await
    else {
        return Err("expected upgrade from primary relay to direct".into());
    };
    assert_eq!(on_direct.route.class, RouteClass::DirectLan);
    on_direct.connection.send(b"on-direct".to_vec()).await?;
    assert_eq!(on_direct.connection.receive().await?, b"on-direct");

    direct_task.abort();
    primary_task.abort();
    fallback_task.abort();
    silent_task.abort();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn dial_gate_prioritizes_direct_and_releases_stalled_hold() {
    let gate = DialGate::new(1, Duration::from_secs(5));
    let first = gate.admit(DialRank::Direct).await;
    assert_eq!(gate.in_flight(), 1);
    assert_eq!(gate.max_in_flight(), 1);

    let g_relayed = gate.clone();
    let relayed_waiter = tokio::spawn(async move { g_relayed.admit(DialRank::Relayed).await });
    tokio::task::yield_now().await;

    let g_direct = gate.clone();
    let direct_waiter = tokio::spawn(async move { g_direct.admit(DialRank::Direct).await });
    tokio::task::yield_now().await;

    drop(first);
    let direct_slot = direct_waiter.await.ok();
    assert!(direct_slot.is_some());
    assert!(!relayed_waiter.is_finished());

    tokio::time::advance(Duration::from_secs(5)).await;
    tokio::task::yield_now().await;
    let relayed_slot = relayed_waiter.await.ok();
    assert!(relayed_slot.is_some());
    assert_eq!(gate.max_in_flight(), 1);
}
