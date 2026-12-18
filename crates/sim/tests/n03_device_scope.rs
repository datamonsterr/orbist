use orbist_fleet::{Coordinator, Device, exchange};
use orbist_net::{MemoryNetwork, Transport};
use orbist_protocol::{
    DeviceControl, DeviceKey, NodeKey, PeerIdentity, Role, TailnetId, Timestamp,
    control::{CONFIG_BIT, SettingKey, SettingValue},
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
    let pending = coordinator.edit_device(&node, SettingKey::Cap, SettingValue::Two, 0)?;
    assert!(pending.pending());
    let layers = orbist_engine::setup::device_layers(&pending);
    assert_eq!(layers["Cap"].value.as_deref(), Some("Two"));
    assert_eq!(
        layers["Cap"].winner,
        Some(orbist_engine::setup::LayerSource::Machine)
    );
    assert_eq!(
        layers["Panels"].winner,
        Some(orbist_engine::setup::LayerSource::Template)
    );
    assert_eq!(
        coordinator
            .edit_device(&node, SettingKey::Cap, SettingValue::One, 0)
            .err()
            .ok_or("stale revision accepted")?,
        "Edited elsewhere — review"
    );
    assert!(
        coordinator
            .edit_device(&node, SettingKey::Cap, SettingValue::On, 1)
            .is_err()
    );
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
    Ok(())
}
