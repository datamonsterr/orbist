use std::{net::SocketAddr, sync::Arc, time::Duration};

use orbist_net::{
    Connection, DeviceKey, DialGate, Direct, KeyedTransport, NetError, RaceConfig, RelayEndpoint,
    RelayListener, RelayServer, Roster, Route, RouteRacer, RouteTarget, Transport,
};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use orbist_remote::paths::{DialRank, RouteClass};
use tokio::net::TcpListener;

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
        while let Ok((stream, addr)) = listener.accept_stream().await {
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
    })
}

fn fast_config() -> RaceConfig {
    RaceConfig {
        direct_head_start: Duration::from_millis(25),
        primary_head_start: Duration::from_millis(25),
        fallback_head_start: Duration::from_millis(50),
        open_timeout: Duration::from_secs(3),
        upgrade_timeout: Duration::from_millis(200),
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

    let relay = RelayServer::bind(loopback(), ["secret-token".to_owned()]).await?;
    let relay_ep = RelayEndpoint {
        address: relay.local_address(),
        token: "secret-token".to_owned(),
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
    assert!(!relay.tap().is_empty());
    assert!(!relay.tap().contains_slice(payload));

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
    live_direct_only.connection.send(b"still-direct".to_vec()).await?;
    assert_eq!(live_direct_only.connection.receive().await?, b"still-direct");

    direct_task.abort();
    relay_task.abort();
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_unauthorized_relay_and_impostor_behind_authorized_relay()
-> Result<(), Box<dyn std::error::Error>> {
    let (_, worker_key, home_roster, worker_roster) = paired()?;
    let home_id = identity("home");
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

    let relay = RelayServer::bind(loopback(), ["good-token".to_owned()]).await?;
    let good_ep = RelayEndpoint {
        address: relay.local_address(),
        token: "good-token".to_owned(),
        primary: true,
        enabled: true,
    };
    let bad_ep = RelayEndpoint {
        address: relay.local_address(),
        token: "wrong-token".to_owned(),
        primary: true,
        enabled: true,
    };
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
    assert!(matches!(
        racer.connect(&worker_transport, &home_id, &bad_target).await,
        Err(NetError::Relay(_))
    ));

    let impostor_target = RouteTarget::new(Vec::new()).with_relays(vec![good_ep.clone()], true);
    assert!(matches!(
        racer
            .connect(&worker_transport, &home_id, &impostor_target)
            .await,
        Err(NetError::UnknownPeer(_))
    ));

    relay.revoke("good-token");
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
async fn stalled_direct_keeps_relay_alive_and_upgrade_moves_to_direct_or_primary_relay()
-> Result<(), Box<dyn std::error::Error>> {
    let (home_key, worker_key, home_roster, worker_roster) = paired()?;
    let home_id = identity("home");
    let home_transport = Arc::new(
        KeyedTransport::bind(Direct, home_id.clone(), home_key, home_roster, loopback()).await?,
    );
    let direct_addr = home_transport.local_address();
    let direct_task = spawn_echo_direct(Arc::clone(&home_transport));

    let primary_relay = RelayServer::bind(loopback(), ["tok-p".to_owned()]).await?;
    let fallback_relay = RelayServer::bind(loopback(), ["tok-f".to_owned()]).await?;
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
        home_id.node_key.0.clone(),
    );

    let silent_listener = TcpListener::bind(loopback()).await?;
    let silent_addr = silent_listener.local_addr()?;
    let silent_task = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = silent_listener.accept().await {
            held.push(stream);
        }
    });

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

    let start_target =
        RouteTarget::new(Vec::new()).with_relays(vec![fallback_ep.clone()], true);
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
    live.connection.send(b"still-alive-on-relay".to_vec()).await?;
    assert_eq!(live.connection.receive().await?, b"still-alive-on-relay");

    let primary_task = spawn_echo_relay(
        Arc::clone(&home_transport),
        primary_ep.clone(),
        home_id.node_key.0.clone(),
    );
    let primary_upgrade_target =
        RouteTarget::new(vec![silent_addr]).with_relays(vec![primary_ep.clone(), fallback_ep.clone()], true);
    let Some(mut upgraded_primary) = racer
        .probe_upgrade(
            &worker_transport,
            &home_id,
            &live.route,
            &primary_upgrade_target,
        )
        .await
    else {
        return Err("expected upgrade from fallback relay to primary relay".into());
    };
    assert_eq!(upgraded_primary.route.class, RouteClass::PrimaryRelay);
    upgraded_primary.connection.send(b"on-primary".to_vec()).await?;
    assert_eq!(upgraded_primary.connection.receive().await?, b"on-primary");

    let direct_upgrade_target =
        RouteTarget::new(vec![direct_addr]).with_relays(vec![primary_ep, fallback_ep], true);
    let Some(mut upgraded_direct) = racer
        .probe_upgrade(
            &worker_transport,
            &home_id,
            &upgraded_primary.route,
            &direct_upgrade_target,
        )
        .await
    else {
        return Err("expected upgrade from primary relay to direct".into());
    };
    assert_eq!(upgraded_direct.route.class, RouteClass::DirectLan);
    upgraded_direct.connection.send(b"on-direct".to_vec()).await?;
    assert_eq!(upgraded_direct.connection.receive().await?, b"on-direct");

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
