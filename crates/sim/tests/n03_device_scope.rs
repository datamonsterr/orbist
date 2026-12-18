use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_engine::desktop::{fleet, machine};
use orbist_fleet::{Coordinator, Device, exchange};
use orbist_net::{MemoryNetwork, Transport};
use orbist_protocol::workload::{Order, Poll, Profile};
use orbist_protocol::{
    DeviceControl, DeviceKey, NodeKey, PeerIdentity, Role, TailnetId, Timestamp,
    control::{CONFIG_BIT, SettingKey, SettingValue},
    fleet::Participation,
};
use orbist_store::Store;

#[tokio::test(start_paused = true)]
async fn pending_device_revision_converges_after_reconnect()
-> Result<(), Box<dyn std::error::Error>> {
    orbist_trace::skip!("In-memory worker reconnect and stale revision checks");
    let network = MemoryNetwork::new();
    let bind = |name: &str, last: u8| {
        network.bind(
            PeerIdentity {
                node_key: NodeKey(name.into()),
                tailnet_id: TailnetId("team".into()),
                device_name: name.into(),
            },
            std::net::SocketAddr::from(([100, 64, 4, last], 4100)),
        )
    };
    let home = bind("home", 1);
    let peer = bind("worker", 2);
    let node = peer.local_identity().node_key.clone();
    let folder = tempfile::tempdir()?;
    let store = Store::open(&folder.path().join("home.redb"))?;
    let mut coordinator =
        Coordinator::restore(home.local_identity().clone(), home.local_address(), store)?;
    let mut device = Device::new(DeviceKey::generate()?, Role::Worker);
    device.accept_offer(coordinator.issue_offer("worker", Role::Worker, Timestamp(1_000_000))?);
    exchange(&mut coordinator, &home, &mut device, &peer, Timestamp(0)).await?;
    assert_eq!(
        coordinator
            .status(&node, Timestamp(900_000))
            .ok_or("worker missing")?
            .liveness,
        orbist_fleet::Liveness::Offline
    );
    let initial = machine::device_layers(&coordinator, &node)?;
    assert_eq!(initial["Preset"].value, "Dedicated");
    assert_eq!(initial["Preset"].source, "Default");
    assert_eq!(initial["Cap"].value, "1");
    assert_eq!(initial["Cap"].source, "Worker capacity");
    assert_eq!(initial["Cap"].policy_limit.as_deref(), Some("4"));
    let pending = coordinator.edit_device(&node, SettingKey::Cap, SettingValue::Two, 0)?;
    assert!(pending.pending());
    let layers = machine::device_layers(&coordinator, &node)?;
    assert_eq!(layers["Cap"].value, "1");
    assert!(layers["Cap"].pending);
    assert_eq!(
        coordinator
            .edit_device(&node, SettingKey::Cap, SettingValue::One, 0)
            .err()
            .ok_or("stale revision accepted")?,
        "Edited elsewhere — review"
    );
    assert!(
        coordinator
            .edit_device(&node, SettingKey::Cap, SettingValue::Balanced, 1)
            .is_err()
    );
    let pending =
        coordinator.edit_device(&node, SettingKey::Routing, SettingValue::ExplicitOnly, 1)?;
    assert!(pending.pending());
    assert!(!pending.installed.contains_key(&SettingKey::Routing));
    exchange(
        &mut coordinator,
        &home,
        &mut device,
        &peer,
        Timestamp(900_001),
    )
    .await?;
    let order = device.take_control().ok_or("missing settings order")?;
    let DeviceControl::Configure { values } = order.action else {
        return Err("expected settings".into());
    };
    orbist_engine::desktop::install_revision(folder.path(), order.id & !CONFIG_BIT, &values)?;
    assert_eq!(
        orbist_engine::desktop::installed_setting(folder.path(), SettingKey::Routing)?,
        Some(SettingValue::ExplicitOnly)
    );
    device.report_control(order.id, None);
    exchange(
        &mut coordinator,
        &home,
        &mut device,
        &peer,
        Timestamp(900_002),
    )
    .await?;
    let applied = coordinator.device_settings(&node)?;
    assert!(!applied.pending());
    assert_eq!(applied.installed, pending.values);
    assert!(device.take_control().is_none());
    verify_dispatch(&mut coordinator, &home, &mut device, &peer).await
}

async fn verify_dispatch(
    coordinator: &mut Coordinator,
    home: &orbist_net::MemoryTransport,
    device: &mut Device,
    peer: &orbist_net::MemoryTransport,
) -> Result<(), Box<dyn std::error::Error>> {
    orbist_trace::skip!("Worker advertises four slots but accepts only two reservations");
    let node = peer.local_identity().node_key.clone();
    let profile = Profile {
        project: 7,
        repository: "orbist".into(),
        revision: 42,
        driver: "claude".into(),
        account: "acct-1".into(),
        grants: vec!["read".into()],
    };
    let now = Timestamp(900_003);
    let poll = Poll {
        generation: device.authenticated_generation().unwrap_or_default(),
        profiles: vec![profile.clone()],
        observed_ms: now.0,
        capacity: 4,
        event: None,
        transfer: None,
    };
    {
        let server = async {
            while let Ok(mut connection) = home.accept().await {
                let _ended = orbist_fleet::serve(coordinator, &mut connection, now).await;
            }
            std::future::pending().await
        };
        tokio::select! {
            biased;
            result = device.sync_work(peer,Some(&poll)) => result,
            result = server => result,
        }?
        .ok_or("expected batch")?;
    }
    let view = fleet::view(coordinator, now.0)?;
    assert_eq!(view.workers[0].free_slots, 2);
    assert_eq!(view.workers[0].mode, Participation::ExplicitOnly);
    let config = fleet::config::machine_configuration(coordinator, &node.0)?;
    for key in ["Routing", "Permission", "MCP", "Diagnostics", "Reference"] {
        assert_eq!(
            config
                .settings
                .iter()
                .filter(|row| row.key.eq_ignore_ascii_case(key))
                .count(),
            1
        );
        assert!(
            fleet::config::edit_machine_setting(coordinator, &node.0, key, "fake", now.0).is_err()
        );
    }
    let local = machine::device_layers(coordinator, &coordinator.identity().node_key)?;
    assert_eq!(local["Cap"].value, "4");
    let order = |task: &str| Order {
        attempt: AttemptRef {
            task_id: TaskId(task.into()),
            attempt_id: AttemptId("1".into()),
        },
        origin: "first-mate".into(),
        worker: node.clone(),
        profile: profile.clone(),
        prompt: "implement feature".into(),
        instructions: vec![],
        limits: None,
        handoff: None,
    };
    coordinator.dispatch_order(order("ORB-1"), &[])?;
    coordinator.dispatch_order(order("ORB-2"), &[])?;
    assert_eq!(
        coordinator.dispatch_order(order("ORB-3"), &[]),
        Err(orbist_protocol::Refusal::OutOfScope)
    );
    Ok(())
}
