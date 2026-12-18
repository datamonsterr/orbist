#![allow(clippy::expect_used, clippy::unwrap_used)]
#![cfg(unix)]

mod common;

use std::net::SocketAddr;
use std::rc::Rc;

use common::served::Served;
use common::{assert_seen, click, open_with, press, seen, show_settings};
use gpui::{Entity, TestAppContext, VisualTestContext};
use orbist_desktop::live::{Home, LiveWorkspace};
use orbist_desktop::pages::SettingsTab;
use orbist_desktop::sources::{DeviceAction, DeviceSource};
use orbist_desktop::ui::Shell;
use orbist_engine::execution::{
    Authentication, Harness, Host, Method, Probe, Programs, Scrubber, connect,
};
use orbist_fleet::{Device, Link, Replica, Replicated, Topology, exchange};
use orbist_net::{MemoryNetwork, MemoryTransport, Transport};
use orbist_protocol::{
    DEVICE_CONTROL, DeviceControl, DeviceKey, NodeKey, PeerIdentity, Role, TailnetId, Timestamp,
};
use orbist_store::Store;
use secrecy::SecretString;

fn window<'a>(
    cx: &'a mut TestAppContext,
    home: &Rc<Home>,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(home))))
}

fn bind(network: &MemoryNetwork, name: &str, last: u8) -> MemoryTransport {
    let identity = PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId("local".to_owned()),
        device_name: name.to_owned(),
    };
    network.bind(identity, SocketAddr::from(([100, 64, 4, last], 4100)))
}

struct Installed;

impl Host for Installed {
    fn probe(&mut self, _harness: Harness) -> Option<Probe> {
        Some(Probe {
            version: "2".into(),
            methods: vec![Method::Subscription],
        })
    }

    fn authenticate(&mut self, harness: Harness, _method: Method) -> Authentication {
        Authentication::Identity(format!("{harness:?}-team"))
    }
}

fn now_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after 1970")
            .as_millis(),
    )
    .expect("milliseconds fit")
}

fn run_exchange(
    coordinator: &mut orbist_fleet::Coordinator,
    home: &MemoryTransport,
    device: &mut Device,
    peer: &MemoryTransport,
    now: Timestamp,
) {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("exchange runtime");
                rt.block_on(exchange(coordinator, home, device, peer, now))
                    .expect("exchange succeeds");
            })
            .join()
            .expect("exchange thread");
    });
}

fn enroll(served: &Served) -> (MemoryTransport, MemoryTransport, Device, NodeKey) {
    served.seed(move |coordinator| {
        let scrubber =
            Scrubber::new([SecretString::from("unused-secret".to_owned())]).expect("scrubber");
        let journal = &mut orbist_engine::desktop::Journal(coordinator);
        connect(
            journal,
            &mut Installed,
            &scrubber,
            Harness::Claude,
            Method::Subscription,
        )
        .expect("connect home account");

        let network = MemoryNetwork::new();
        let home_transport = network.bind(coordinator.identity().clone(), coordinator.address());
        let studio_transport = bind(&network, "studio", 2);
        let legacy_transport = bind(&network, "legacy", 3);
        let legacy_node = legacy_transport.local_identity().node_key.clone();

        let mut studio = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
        let mut legacy = Device::new(DeviceKey::generate().unwrap(), Role::Worker);

        let now = now_ms();
        let studio_offer = coordinator
            .issue_offer("studio", Role::Worker, Timestamp(now + 1_000_000))
            .expect("studio offer");
        studio.accept_offer(studio_offer);

        let legacy_offer = coordinator
            .issue_offer("legacy", Role::Worker, Timestamp(now + 1_000_000))
            .expect("legacy offer");
        legacy.accept_offer(legacy_offer);

        run_exchange(
            coordinator,
            &home_transport,
            &mut studio,
            &studio_transport,
            Timestamp(now),
        );
        run_exchange(
            coordinator,
            &home_transport,
            &mut legacy,
            &legacy_transport,
            Timestamp(now),
        );

        coordinator
            .withdraw_capability(&legacy_node, DEVICE_CONTROL)
            .expect("withdraw capability");
        (home_transport, studio_transport, studio, legacy_node)
    })
}

fn verify_rows(served: &Served, cx: &mut VisualTestContext, legacy_node: NodeKey) {
    let board = served.devices();
    assert!(board.devices.len() >= 3);
    for computer in board.devices.iter().filter(|d| !d.phone) {
        assert!(
            !computer.address.is_empty(),
            "address blank for {}",
            computer.name
        );
        assert!(
            !computer.status.is_empty(),
            "status blank for {}",
            computer.name
        );
    }
    let home_row = &board.devices[0];
    assert!(
        home_row.accounts.iter().any(|a| a.contains("Claude-team")),
        "home accounts should include connected account: {:?}",
        home_row.accounts
    );
    let studio_row = board
        .devices
        .iter()
        .find(|d| d.name == "studio")
        .expect("studio row");
    assert_eq!(studio_row.address, "100.64.4.2:4100");
    assert_eq!(studio_row.status, "Up to date");
    assert!(studio_row.control_unavailable.is_none());

    let legacy_row = board
        .devices
        .iter()
        .find(|d| d.name == "legacy")
        .expect("legacy row");
    assert!(
        legacy_row.control_unavailable.is_some(),
        "unsupported peer must report unavailable reason"
    );

    click(cx, "legacy: More");
    assert_seen(
        cx,
        &[
            "legacy: Update app — Peer does not support remote update or restart",
            "legacy: Restart Orbist — Peer does not support remote update or restart",
        ],
    );
    served.device_action("legacy", DeviceAction::Update);
    served.settle();
    let legacy_order =
        served.seed(move |coordinator| coordinator.control(&legacy_node).expect("control lookup"));
    assert!(
        legacy_order.is_none(),
        "must not send control order to unsupported peer"
    );
}

fn verify_edits(served: &Served) {
    served.seed(|coordinator| {
        coordinator
            .withdraw_capability(
                &NodeKey("node-studio".to_owned()),
                orbist_protocol::DEVICE_RESTART,
            )
            .expect("update-only worker");
    });
    served.device_action("studio", DeviceAction::Restart);
    served.settle();
    assert_eq!(
        served
            .devices()
            .devices
            .iter()
            .find(|row| row.name == "studio")
            .unwrap()
            .status,
        "Restarted"
    );

    served.device_action("studio", DeviceAction::Rename("studio-pro".to_owned()));
    served.settle();
    served.device_action(
        "studio-pro",
        DeviceAction::ChangeAddress("100.64.4.99:4100".to_owned()),
    );
    served.settle();

    let renamed_board = served.devices();
    let renamed = renamed_board
        .devices
        .iter()
        .find(|d| d.name == "studio-pro")
        .expect("renamed studio row");
    assert_eq!(renamed.address, "100.64.4.99:4100");
}

fn isolated_standby(folder: &tempfile::TempDir) -> (Link, Link) {
    let topology = Topology {
        data_voters: vec!["home".to_owned(), "standby".to_owned()],
        witness: Some("cloud-witness".to_owned()),
    };

    let home_link = Link::new(
        Replica::open(
            "home",
            Store::open(&folder.path().join("home-replica.redb")).unwrap(),
            topology.clone(),
        )
        .unwrap(),
    );
    let standby_link = Link::new(
        Replica::open(
            "standby",
            Store::open(&folder.path().join("standby-replica.redb")).unwrap(),
            topology.clone(),
        )
        .unwrap(),
    );
    let witness_link = Link::new(
        Replica::open(
            "cloud-witness",
            Store::open(&folder.path().join("witness-replica.redb")).unwrap(),
            topology,
        )
        .unwrap(),
    );

    {
        let mut home_peers = [standby_link.clone(), witness_link.clone()];
        home_link
            .lock()
            .submit(&[], &mut home_peers)
            .expect("replicate initial commit");
    }

    {
        let mut isolated: [Link; 0] = [];
        let blocked = standby_link.lock().campaign(&mut isolated);
        assert!(blocked.is_err(), "isolated standby must be blocked");
    }

    (standby_link, witness_link)
}

#[gpui::test]
fn live_devices_worker_rollout(cx: &mut TestAppContext) {
    orbist_trace::skip!("Exercises coordinator rollout orders over in-memory transport");
    let folder = tempfile::tempdir().expect("temporary home");
    let served = Served::new(folder.path(), Programs::none());
    let (home, remote, mut studio, _) = enroll(&served);
    let (home, remote, mut studio) = served.seed(move |coordinator| {
        coordinator
            .require_worker_version("2.0.0")
            .expect("require worker version");
        run_exchange(
            coordinator,
            &home,
            &mut studio,
            &remote,
            Timestamp(now_ms()),
        );
        (home, remote, studio)
    });
    let (shell, cx) = window(cx, &served);
    press(cx, "enter");
    show_settings(&shell, cx, SettingsTab::Devices);
    assert!(seen(
        cx,
        "Waiting for workers · studio needs to confirm 2.0.0"
    ));
    served.seed(move |coordinator| {
        let order = studio.take_control().expect("worker update order");
        studio.report_control(order.id, Some("private failure detail".into()));
        run_exchange(
            coordinator,
            &home,
            &mut studio,
            &remote,
            Timestamp(now_ms()),
        );
    });
    served.settle();
    cx.run_until_parked();
    let board = served.devices();
    let worker = board
        .devices
        .iter()
        .find(|d| d.name == "studio")
        .expect("studio row");
    assert_eq!(worker.status, "Version mismatch");
    assert!(seen(
        cx,
        "Version mismatch on studio. Update to 2.0.0 manually to resume work."
    ));
    assert!(!seen(
        cx,
        "Waiting for workers · studio needs to confirm 2.0.0"
    ));
}

#[gpui::test]
fn a_standalone_computer_lists_its_global_first_mate(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let served = Served::new(folder.path(), Programs::none());
    let (shell, cx) = window(cx, &served);
    press(cx, "enter");
    show_settings(&shell, cx, SettingsTab::Devices);
    let computer = served.devices().standby.active;
    assert_seen(cx, &[&format!("Global: {computer}")]);
    assert!(!seen(cx, "No first mates yet"));
    assert!(!seen(cx, "First mate: Take over"));
}

#[gpui::test]
fn live_devices_rows_and_control_actions_over_a_two_computer_fleet(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let served = Served::new(folder.path(), Programs::none());

    let (home_transport, studio_transport, studio, legacy_node) = enroll(&served);
    let (shell, cx) = window(cx, &served);
    press(cx, "enter");
    show_settings(&shell, cx, SettingsTab::Devices);

    verify_rows(&served, cx, legacy_node);
    click(cx, "studio: More");
    click(cx, "studio: Update app");
    served.settle();
    cx.run_until_parked();

    let after_order = served.devices();
    let studio_row = after_order
        .devices
        .iter()
        .find(|d| d.name == "studio")
        .expect("studio row");
    assert_eq!(studio_row.status, "Updating 0%");
    assert_eq!(studio_row.progress, Some(0));
    let waiting = format!(
        "Waiting for workers · studio needs to confirm {}",
        env!("CARGO_PKG_VERSION")
    );
    assert!(seen(cx, &waiting));

    let (home_transport, studio_transport, mut studio) = served.seed(move |coordinator| {
        let mut studio = studio;
        let now = now_ms();
        run_exchange(
            coordinator,
            &home_transport,
            &mut studio,
            &studio_transport,
            Timestamp(now),
        );
        let order = studio.take_control().expect("studio got update order");
        assert!(matches!(order.action, DeviceControl::Update { .. }));
        studio.report_control(order.id, None);
        run_exchange(
            coordinator,
            &home_transport,
            &mut studio,
            &studio_transport,
            Timestamp(now + 1),
        );
        (home_transport, studio_transport, studio)
    });

    let after_update = served.devices();
    let studio_row = after_update
        .devices
        .iter()
        .find(|d| d.name == "studio")
        .expect("studio row");
    assert!(
        studio_row.status.starts_with("Updated to "),
        "unexpected update outcome: {}",
        studio_row.status
    );
    assert_eq!(studio_row.progress, None);
    served.settle();
    cx.run_until_parked();
    assert!(!seen(cx, &waiting));

    click(cx, "studio: More");
    click(cx, "studio: Restart Orbist");
    served.settle();
    cx.run_until_parked();

    let after_restart_order = served.devices();
    let studio_row = after_restart_order
        .devices
        .iter()
        .find(|d| d.name == "studio")
        .expect("studio row");
    assert_eq!(studio_row.status, "Restarting");

    served.seed(move |coordinator| {
        let now = now_ms();
        run_exchange(
            coordinator,
            &home_transport,
            &mut studio,
            &studio_transport,
            Timestamp(now),
        );
        let order = studio.take_control().expect("studio got restart order");
        assert_eq!(order.action, DeviceControl::Restart);
        studio.report_control(order.id, None);
        run_exchange(
            coordinator,
            &home_transport,
            &mut studio,
            &studio_transport,
            Timestamp(now + 1),
        );
    });

    let after_restart = served.devices();
    let studio_row = after_restart
        .devices
        .iter()
        .find(|d| d.name == "studio")
        .expect("studio row");
    assert_eq!(studio_row.status, "Restarted");

    verify_edits(&served);
}

#[gpui::test]
fn live_standby_shows_blocked_election_and_goes_quiet_after_failover(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let (standby_link, witness_link) = isolated_standby(&folder);
    let service_dir = folder.path().join("standby-service");
    let service = orbist_headless::testing::Embedded::start_durable(
        &service_dir,
        Programs::none(),
        Replicated::new(standby_link.clone(), vec![witness_link.clone()]),
    )
    .expect("embedded standby service");
    let live_home = Home::connect(&service_dir, &service_dir).expect("connect to standby service");
    live_home.settle();

    {
        let (shell, cx) = window(cx, &live_home);
        press(cx, "enter");
        show_settings(&shell, cx, SettingsTab::Devices);

        let board = live_home.devices();
        assert!(
            board.standby.checkpoint.contains("event "),
            "checkpoint should include real event index: {}",
            board.standby.checkpoint
        );
        assert_eq!(board.standby.gap.as_deref(), Some("0 events behind"));
        assert_eq!(
            board.standby.witness.as_deref(),
            Some("cloud-witness, voting only")
        );
        assert_eq!(
            board.standby.election.as_deref(),
            Some("blocked: only one vote is reachable")
        );
        assert!(
            board.standby.remedy.is_some(),
            "blocked election must show a remedy"
        );
        assert_seen(
            cx,
            &[
                "Witness: cloud-witness, voting only",
                "Election: blocked: only one vote is reachable",
            ],
        );

        drop(shell);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    drop(live_home);
    drop(service);

    {
        let mut peers = [witness_link.clone()];
        standby_link
            .lock()
            .campaign(&mut peers)
            .expect("standby wins failover with witness");
    }

    let promoted_dir = folder.path().join("promoted-service");
    let _promoted_service = orbist_headless::testing::Embedded::start_durable(
        &promoted_dir,
        Programs::none(),
        Replicated::new(standby_link.clone(), vec![witness_link.clone()]),
    )
    .expect("embedded promoted standby service");
    let promoted_home =
        Home::connect(&promoted_dir, &promoted_dir).expect("connect to promoted service");
    promoted_home.settle();

    let (shell, cx) = window(cx, &promoted_home);
    press(cx, "enter");
    show_settings(&shell, cx, SettingsTab::Devices);

    let after = promoted_home.devices();
    assert_eq!(after.standby.active, "standby");
    assert!(
        after.standby.election.is_none(),
        "successful failover must be quiet (no election banner): {:?}",
        after.standby.election
    );
    assert!(
        after.standby.remedy.is_none(),
        "successful failover must be quiet (no remedy): {:?}",
        after.standby.remedy
    );
    assert!(!seen(cx, "Election: blocked: only one vote is reachable"));
}

#[gpui::test]
fn picker_edits_only_the_selected_worker(cx: &mut TestAppContext) {
    use orbist_protocol::control::{CONFIG_BIT, SettingKey, SettingValue};
    orbist_trace::skip!("Exercise scoped settings through the desktop");
    let folder = tempfile::tempdir().unwrap();
    let served = Served::new(folder.path(), Programs::none());
    let (shell, cx) = window(cx, &served);
    press(cx, "enter");
    show_settings(&shell, cx, SettingsTab::Intelligence);
    assert!(!seen(cx, "Device"));
    let (home, peer, mut studio, _) = enroll(&served);
    show_settings(&shell, cx, SettingsTab::Intelligence);
    click(cx, "Device");
    click(cx, "Device: studio");
    assert_seen(cx, &["Editing studio", "Sign in on studio"]);
    let initial = [
        "Preset: Balanced",
        "Preset: Background",
        "Preset: Dedicated",
    ]
    .into_iter()
    .find(|label| seen(cx, label))
    .expect("applied worker preset");
    let expected = if initial == "Preset: Background" {
        SettingValue::Balanced
    } else {
        SettingValue::Background
    };
    click(cx, initial);
    served.settle();
    assert_seen(cx, &[initial]);
    let worker = folder.path().join("studio");
    std::fs::create_dir(&worker).unwrap();
    served.seed(move |coordinator| {
        let node = peer.local_identity().node_key.clone();
        run_exchange(coordinator, &home, &mut studio, &peer, Timestamp(now_ms()));
        let order = studio.take_control().unwrap();
        let values = match order.action {
            DeviceControl::Configure { values } => Some(values),
            _ => None,
        }
        .expect("expected settings");
        orbist_engine::desktop::install_revision(&worker, order.id & !CONFIG_BIT, &values).unwrap();
        let installed = orbist_engine::desktop::applied_device_settings(&worker).unwrap();
        assert_eq!(installed[0].value, format!("{expected:?}"));
        studio.report_control(order.id, None);
        run_exchange(coordinator, &home, &mut studio, &peer, Timestamp(now_ms()));
        let read = coordinator.device_settings(&node).unwrap();
        assert_eq!(read.applied, 1);
        assert_eq!(read.installed[&SettingKey::Preset], expected);
        assert_eq!(
            coordinator
                .device_settings(&coordinator.identity().node_key)
                .unwrap()
                .desired,
            0
        );
    });
    for tab in [
        SettingsTab::Models,
        SettingsTab::Routing,
        SettingsTab::Limits,
        SettingsTab::Devices,
        SettingsTab::General,
        SettingsTab::Keyboard,
        SettingsTab::Appearance,
    ] {
        show_settings(&shell, cx, tab);
        assert!(!seen(cx, "Device"));
    }
    show_settings(&shell, cx, SettingsTab::Intelligence);
    assert_seen(cx, &["Editing studio"]);
    click(cx, "Device");
    click(cx, "Device: studio");
    assert_seen(cx, &[&format!("Preset: {expected:?}")]);
}

#[gpui::test]
fn panels_keep_local_controls_while_a_worker_is_selected(cx: &mut TestAppContext) {
    orbist_trace::skip!("Verify panel layout stays on this desktop");
    let folder = tempfile::tempdir().unwrap();
    let served = Served::new(folder.path(), Programs::none());
    let _fleet = enroll(&served);
    let (shell, cx) = window(cx, &served);
    press(cx, "enter");
    show_settings(&shell, cx, SettingsTab::Intelligence);
    click(cx, "Device");
    click(cx, "Device: studio");
    show_settings(&shell, cx, SettingsTab::Panels);
    assert!(!seen(cx, "Device"));
    assert!(!seen(cx, "Editing studio"));
    assert_seen(cx, &["Reset to defaults: Reset"]);
    show_settings(&shell, cx, SettingsTab::Projects);
    assert_seen(cx, &["Editing studio"]);
}

#[cfg(any(debug_assertions, feature = "alpha"))]
fn verify_worker_tools(data: &std::path::Path) {
    use orbist_engine::execution::NativeLaunch;
    orbist_trace::skip!("Check the production worker launch policy after desktop edits");
    let launch = NativeLaunch::system(Harness::Claude).unwrap();
    let (launch, ask) = launch.worker_settings(data, Harness::Claude).unwrap();
    assert!(ask);
    assert!(
        !launch
            .arguments
            .iter()
            .any(|arg| arg == "bypassPermissions")
    );
    assert!(
        launch
            .arguments
            .iter()
            .any(|arg| arg == "--strict-mcp-config")
    );
}

#[cfg(any(debug_assertions, feature = "alpha"))]
#[gpui::test]
fn scoped_pages_change_worker_launch_and_show_its_receipt(cx: &mut TestAppContext) {
    use orbist_engine::desktop::{install_revision, installed_setting};
    use orbist_protocol::control::{CONFIG_BIT, SettingKey, SettingValue};
    orbist_trace::skip!("Follow desktop edits through worker delivery and effective readback");
    let folder = tempfile::tempdir().unwrap();
    let served = Served::new(folder.path(), Programs::none());
    let (shell, cx) = window(cx, &served);
    press(cx, "enter");
    let edits = [
        (
            SettingsTab::Projects,
            "Tool permission: Inherit",
            "Tool permission: Ask before tools",
            SettingKey::Permission,
            SettingValue::Ask,
        ),
        (
            SettingsTab::Integrations,
            "MCP: Configured servers",
            "MCP: Disabled",
            SettingKey::Mcp,
            SettingValue::Disabled,
        ),
        (
            SettingsTab::Observe,
            "Health readings in trace: Normal",
            "Health readings in trace: Quiet",
            SettingKey::Diagnostics,
            SettingValue::Quiet,
        ),
        (
            SettingsTab::Intelligence,
            "Routing: Automatic",
            "Routing: Explicit only",
            SettingKey::Routing,
            SettingValue::ExplicitOnly,
        ),
    ];
    for (tab, before, _, key, _) in edits {
        show_settings(&shell, cx, tab);
        assert!(!seen(cx, "Device"));
        assert_eq!(seen(cx, before), key != SettingKey::Routing);
    }
    show_settings(&shell, cx, SettingsTab::Secrets);
    assert!(!seen(cx, "Device"));
    assert_seen(cx, &["Credential reference: Automatic"]);
    let (home, peer, mut studio, _) = enroll(&served);
    show_settings(&shell, cx, SettingsTab::Secrets);
    click(cx, "Device");
    click(cx, "Device: studio");
    assert_seen(cx, &["Editing studio", "Credential reference: Automatic"]);
    assert!(!seen(cx, "Check again"));
    for (tab, before, _, _, _) in edits {
        show_settings(&shell, cx, tab);
        assert_seen(cx, &["Device", "Editing studio", before]);
        assert_eq!(
            seen(cx, "Sign in on studio"),
            tab == SettingsTab::Intelligence
        );
        click(cx, before);
        served.settle();
    }
    let worker = folder.path().join("studio");
    std::fs::create_dir(&worker).unwrap();
    served.seed(move |coordinator| {
        let node = peer.local_identity().node_key.clone();
        run_exchange(coordinator, &home, &mut studio, &peer, Timestamp(now_ms()));
        let order = studio.take_control().unwrap();
        let values = match order.action {
            DeviceControl::Configure { values } => Some(values),
            _ => None,
        }
        .expect("worker configuration");
        install_revision(&worker, order.id & !CONFIG_BIT, &values).unwrap();
        verify_worker_tools(&worker);
        studio.report_control(order.id, None);
        run_exchange(coordinator, &home, &mut studio, &peer, Timestamp(now_ms()));
        let config = coordinator.device_settings(&node).unwrap();
        for (_, _, _, key, value) in edits {
            assert_eq!(installed_setting(&worker, key).unwrap(), Some(value));
            assert_eq!(config.installed[&key], value);
        }
        assert_eq!(
            coordinator
                .device_settings(&coordinator.identity().node_key)
                .unwrap()
                .desired,
            0
        );
    });
    click(cx, "Device");
    click(cx, "Device: studio");
    for (tab, _, after, _, _) in edits {
        show_settings(&shell, cx, tab);
        assert_seen(cx, &[after]);
        assert_eq!(seen(cx, "Online · rev 4/4"), tab == SettingsTab::Observe);
    }
}

#[gpui::test]
fn live_home_move_mid_move_reopen_fallback_cancel_retry_and_takeover(cx: &mut TestAppContext) {
    use orbist_headless::testing::Embedded;
    use orbist_protocol::fleet::HomeMoveView;

    let older_peer_move: HomeMoveView = serde_json::from_str(
        r#"{"id":"mv-legacy","source":"home","target":"studio","step":3,"stage":"Copying files","text":"Step 3 of 6","status":"active"}"#,
    )
    .expect("deserialize older-peer HomeMoveView without receiver");
    assert_eq!(older_peer_move.receiver, None);
    assert_eq!(older_peer_move.steps, []);

    let folder = tempfile::tempdir().expect("temp folder");
    let topology = Topology {
        data_voters: vec!["home".to_owned(), "standby".to_owned()],
        witness: None,
    };
    let home_link = Link::new(
        Replica::open(
            "home",
            Store::open(&folder.path().join("home-replica.redb")).unwrap(),
            topology.clone(),
        )
        .unwrap(),
    );
    let standby_link = Link::new(
        Replica::open(
            "standby",
            Store::open(&folder.path().join("standby-replica.redb")).unwrap(),
            topology.clone(),
        )
        .unwrap(),
    );
    home_link
        .lock()
        .submit(&[], &mut [standby_link.clone()])
        .expect("replicate initial commit");

    standby_link
        .lock()
        .accept_moves_into(folder.path().join("stage"));
    assert!(home_link.confirm(std::slice::from_ref(&standby_link)));
    let home_dir = folder.path().join("home-service");
    let launch = || {
        Embedded::start_durable(
            &home_dir,
            Programs::none(),
            Replicated::new(home_link.clone(), vec![standby_link.clone()]),
        )
        .expect("start primary service")
    };
    let home_service = launch();
    let original = {
        let live = Home::connect(&home_dir, &home_dir).expect("connect to home");
        live.settle();
        let (shell, cx) = window(cx, &live);
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(2400.0)));
        press(cx, "enter");
        show_settings(&shell, cx, SettingsTab::Devices);
        click(cx, "Move home to standby");
        live.settle();
        let started = live.devices().home_move.expect("started move");
        assert_eq!(started.steps.len(), 6);
        drop(shell);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        started.id
    };
    let moving = original.clone();
    home_service
        .run(move |home| {
            for now in 101..105 {
                home.advance_home_move(&moving, &[], now)
                    .expect("copy and stage");
            }
        })
        .expect("advance move to receiver checks");
    drop(home_service);
    let home_service = launch();
    let live_home = Home::connect(&home_dir, &home_dir).expect("connect to primary service");
    live_home.settle();
    verify_retry(cx, &live_home, &original);
    drop(live_home);
    drop(home_service);

    verify_takeover(cx, &folder, &home_link, &standby_link);
}

fn verify_retry(cx: &mut TestAppContext, live_home: &Rc<Home>, original: &str) {
    {
        let (shell, cx) = window(cx, live_home);
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(2400.0)));
        press(cx, "enter");
        show_settings(&shell, cx, SettingsTab::Devices);

        let board = live_home.devices();
        let mv = board
            .home_move
            .as_ref()
            .expect("recovered active home move");
        assert_eq!(mv.id, original);
        assert_eq!(mv.receiver.as_deref(), Some("checking"));
        assert_eq!(mv.target, "standby");
        assert_eq!(mv.steps.len(), 6);
        assert_seen(cx, &["Cancel move"]);

        click(cx, "Cancel move");
        cx.run_until_parked();
        live_home.settle();
        let cancelled = live_home.devices();
        assert_eq!(
            cancelled.home_move.as_ref().map(|m| m.status.as_str()),
            Some("cancelled")
        );
        assert_seen(cx, &["Move to standby: Retry the move"]);
        click(cx, "Move to standby: Retry the move");
        live_home.settle();
        let retried = live_home.devices().home_move.expect("retried move");
        assert_eq!(retried.status, "active");
        assert_ne!(retried.id, original);
        live_home.cancel_home_move(&retried.id);
        live_home.settle();
        drop(shell);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
}

fn verify_takeover(
    cx: &mut TestAppContext,
    folder: &tempfile::TempDir,
    home_link: &Link,
    standby_link: &Link,
) {
    use orbist_headless::testing::Embedded;
    {
        let isolated = folder.path().join("isolated");
        let _service = Embedded::start_durable(
            &isolated,
            Programs::none(),
            Replicated::new(standby_link.clone(), Vec::<Link>::new()),
        )
        .unwrap();
        let live = Home::connect(&isolated, &isolated).unwrap();
        live.settle();
        let (shell, cx) = window(cx, &live);
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(2400.0)));
        press(cx, "enter");
        show_settings(&shell, cx, SettingsTab::Devices);
        click(cx, "Take over");
        click(cx, "Confirm take over");
        assert_seen(
            cx,
            &[
                "The current home cannot be reached, so this computer cannot safely take over. Start the home again, then try Take over.",
            ],
        );
        assert!(standby_link.lock().authority().is_none());
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    let standby_dir = folder.path().join("standby-service");
    let standby_service = Embedded::start_durable(
        &standby_dir,
        Programs::none(),
        Replicated::new(standby_link.clone(), vec![home_link.clone()]),
    )
    .expect("start standby service");
    standby_service
        .run(|coordinator| {
            assert!(
                coordinator.manual_takeover(false).is_err(),
                "unconfirmed manual takeover must be refused"
            );
        })
        .expect("verify unconfirmed refusal");

    let live_standby =
        Home::connect(&standby_dir, &standby_dir).expect("connect to standby service");
    live_standby.settle();
    let (standby_shell, standby_cx) = window(cx, &live_standby);
    standby_cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(2400.0)));
    press(standby_cx, "enter");
    show_settings(&standby_shell, standby_cx, SettingsTab::Devices);
    assert_seen(standby_cx, &["First mate: Take over"]);
    click(standby_cx, "Take over");
    assert_seen(
        standby_cx,
        &[
            "Confirm takeover of the active home on this standby?",
            "Confirm take over",
        ],
    );
    click(standby_cx, "Confirm take over");
    standby_cx.run_until_parked();
    live_standby.settle();
    assert_eq!(home_link.lock().redirect(), "standby");

    assert!(
        standby_link.lock().authority().is_some(),
        "confirmed manual takeover must promote standby"
    );
    assert!(
        home_link.lock().authority().is_none(),
        "standby takeover must fence returning old home"
    );
}

#[gpui::test]
fn live_standby_panel_shows_witness_reachable_and_unreachable(cx: &mut TestAppContext) {
    use orbist_headless::testing::Embedded;

    let folder = tempfile::tempdir().expect("temp folder");
    let topology = Topology {
        data_voters: vec!["home".to_owned(), "standby".to_owned()],
        witness: Some("cloud-witness".to_owned()),
    };
    let home_link = Link::new(
        Replica::open(
            "home",
            Store::open(&folder.path().join("home-replica.redb")).unwrap(),
            topology.clone(),
        )
        .unwrap(),
    );
    let standby_link = Link::new(
        Replica::open(
            "standby",
            Store::open(&folder.path().join("standby-replica.redb")).unwrap(),
            topology.clone(),
        )
        .unwrap(),
    );
    let provider = std::sync::Arc::new(
        orbist_cloud::FakeProvider::managed("cloud-witness")
            .expect("fake witness provider")
            .with_key(b"test-key"),
    );
    let witness_follower =
        orbist_fleet::RemoteWitness::new("ws-live", "cloud-witness", &topology, provider.clone())
            .with_key(b"test-key");
    provider.set_offline(true);
    {
        let mut init_peers: Vec<&dyn orbist_fleet::Follower> =
            vec![&standby_link, &witness_follower];
        home_link
            .lock()
            .submit(&[], &mut init_peers)
            .expect("replicate initial state");
    }
    assert!(
        standby_link
            .lock()
            .campaign(&mut [&witness_follower as &dyn orbist_fleet::Follower])
            .is_err()
    );

    let standby_dir = folder.path().join("standby-witness-view");
    let standby_service = Embedded::start_durable(
        &standby_dir,
        Programs::none(),
        Replicated::new(standby_link.clone(), Vec::<Link>::new()),
    )
    .expect("start standby service");

    let live = Home::connect(&standby_dir, &standby_dir).expect("connect to standby");
    live.settle();
    {
        let (shell, cx) = window(cx, &live);
        press(cx, "enter");
        show_settings(&shell, cx, SettingsTab::Devices);
        assert_seen(cx, &["Witness: cloud-witness, voting only (unreachable)"]);

        drop(shell);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    drop(live);
    drop(standby_service);
    provider.set_offline(false);
    standby_link
        .lock()
        .campaign(&mut [&witness_follower as &dyn orbist_fleet::Follower])
        .expect("cloud witness grants one vote");
    let promoted_dir = folder.path().join("promoted");
    let _promoted = Embedded::start_durable(
        &promoted_dir,
        Programs::none(),
        Replicated::new(standby_link, vec![witness_follower]),
    )
    .unwrap();
    let live = Home::connect(&promoted_dir, &promoted_dir).unwrap();
    live.settle();
    let (shell, cx) = window(cx, &live);
    press(cx, "enter");
    show_settings(&shell, cx, SettingsTab::Devices);
    assert_seen(cx, &["Witness: cloud-witness, voting only (reachable)"]);
}

fn verify_fresh_offer(served: &Served) {
    use orbist_desktop::flows::{Enrollment, Pairing, Profile};

    served.set_enrollment(Some(Enrollment {
        state: Pairing::Paired,
        chosen: Some(Profile::Worker),
    }));
    served.discover_devices().unwrap();
    served.settle();
    let fresh = served.devices();
    assert!(fresh.pairing.is_none());
    let enrollment = fresh.enrollment.unwrap();
    assert_eq!(enrollment.state, Pairing::Discovered);
    assert!(enrollment.chosen.is_none());
}

#[gpui::test]
fn live_n02_discovery_pairing_route_and_revocation(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("tempdir");
    let served = Served::new(folder.path(), Programs::none());
    let (_shell, visual_cx) = window(cx, &served);
    press(visual_cx, "enter");

    let candidate_node = NodeKey("node-builder-linux".to_owned());
    served.seed({
        let node = candidate_node.clone();
        move |coordinator| {
            coordinator.report_discovered(orbist_protocol::fleet::DiscoveredDevice {
                id: node.0.clone(),
                name: "builder-linux".to_owned(),
                address: "100.64.5.9".to_owned(),
                transport: "Tailscale".to_owned(),
                fingerprint: node.0,
            });
        }
    });

    let discovered: Vec<_> = served
        .discover_devices()
        .expect("discover devices")
        .into_iter()
        .filter(|device| device.id == candidate_node.0)
        .collect();
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0].name, "builder-linux");
    let initial_count = served.devices().devices.iter().filter(|d| !d.phone).count();
    assert_eq!(
        initial_count, 1,
        "discovery alone must not enroll any computer"
    );

    let now = now_ms();
    let pairing = served
        .authorize_pairing(
            "builder-linux",
            orbist_protocol::cloud::Profile::Worker,
            Some("100.64.5.9"),
            None,
        )
        .expect("authorize pairing");
    assert!(
        pairing.expires_at_ms > now,
        "pairing must carry a real future expiry"
    );
    assert!(
        pairing.join_command.contains("--join-file"),
        "join command must reference token file cleanly: {}",
        pairing.join_command
    );
    assert!(
        !pairing.join_command.contains("secret="),
        "join command must never place secrets in argv"
    );

    served.discover_devices().unwrap();
    assert_eq!(served.devices().pairing.unwrap().offer_id, pairing.offer_id);

    let token_path = pairing
        .join_command
        .split("--join-file ")
        .nth(1)
        .expect("join file path")
        .trim()
        .to_owned();
    let token_text = std::fs::read_to_string(&token_path).expect("token file readable");
    let offer: orbist_protocol::PairingOffer = token_text.trim().parse().expect("valid offer");

    served.seed(move |coordinator| {
        let network = MemoryNetwork::new();
        let home_transport = network.bind(coordinator.identity().clone(), coordinator.address());
        let worker_transport = bind(&network, "builder-linux", 9);
        let mut worker = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
        worker.set_route("Relay");
        worker.accept_offer(offer);
        run_exchange(
            coordinator,
            &home_transport,
            &mut worker,
            &worker_transport,
            Timestamp(now_ms()),
        );
    });

    let board = served.devices();
    let row = board
        .devices
        .iter()
        .find(|d| d.name == "builder-linux")
        .expect("builder-linux enrolled");
    assert_eq!(row.route.as_deref(), Some("Relay"));
    assert!(row.last_contact_ms.is_some());

    assert_eq!(
        board.pairing.unwrap().status,
        orbist_protocol::fleet::PairingStatus::Paired
    );
    verify_fresh_offer(&served);

    served
        .revoke_pairing("builder-linux")
        .expect("revoke pairing");
    served.settle();
    let status = served.seed(|coordinator| {
        coordinator.status(&NodeKey("node-builder-linux".to_owned()), coordinator.now())
    });
    assert!(status.is_none_or(|s| s.liveness == orbist_fleet::Liveness::Revoked));
}

#[gpui::test]
fn live_n03_per_machine_effective_configuration_conflicts_and_revision_gating(
    _cx: &mut TestAppContext,
) {
    let folder = tempfile::tempdir().expect("tempdir");
    let served = Served::new(folder.path(), Programs::none());
    let _ = enroll(&served);

    let board = served.devices();
    assert!(
        !board.configurations.is_empty(),
        "live fleet must project real per-machine configurations"
    );

    served.settle();
    served.seed(|home| {
        let studio = NodeKey("node-studio".to_owned());
        let status = home.status(&studio, home.now()).expect("studio status");
        let config = home
            .lookup(
                orbist_store::Scope::Engine,
                "desktop/machine_config/node-studio",
            )
            .expect("read studio configuration")
            .expect("studio configuration");
        assert_eq!(config.value["last_verified_ms"], status.last_seen.0);
    });

    for key in ["Permission", "MCP", "Routing"] {
        assert!(
            served
                .edit_machine_setting("studio", key, "danger-full-access")
                .is_err()
        );
    }
    let clamped = served
        .edit_machine_setting("studio", "Environment", "danger-full-access")
        .expect("edit environment setting");
    let environment = clamped
        .settings
        .iter()
        .find(|s| s.key == "Environment")
        .expect("environment row");
    assert_eq!(environment.value, "workspace-write");
    assert!(
        environment.policy_limit.is_some(),
        "policy limit clamp must explain why value changed"
    );

    let offline_node = NodeKey("node-offline-worker".to_owned());
    served.seed({
        let node = offline_node.clone();
        move |coordinator| {
            let network = MemoryNetwork::new();
            let home_transport =
                network.bind(coordinator.identity().clone(), coordinator.address());
            let offline_transport = bind(&network, "offline-worker", 12);
            let mut dev = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
            let offer = coordinator
                .issue_offer(
                    "offline-worker",
                    Role::Worker,
                    Timestamp(now_ms() + 1_000_000),
                )
                .expect("offer");
            dev.accept_offer(offer);
            run_exchange(
                coordinator,
                &home_transport,
                &mut dev,
                &offline_transport,
                Timestamp(1_000),
            );
            assert_eq!(
                coordinator
                    .status(&node, coordinator.now())
                    .map(|s| s.liveness),
                Some(orbist_fleet::Liveness::Offline)
            );
        }
    });

    let pending_cfg = served
        .edit_machine_setting("offline-worker", "Harness", "codex")
        .expect("offline edit queues pending revision");
    assert!(pending_cfg.pending_settings.contains(&"Harness".to_owned()));

    let conflict_cfg = served
        .edit_machine_setting("offline-worker", "Harness", "claude")
        .expect("competing edit records conflict");
    let harness_row = conflict_cfg
        .settings
        .iter()
        .find(|s| s.key == "Harness")
        .expect("harness setting");
    assert!(harness_row.conflict.is_some());

    let resolved = served
        .resolve_setting_conflict("offline-worker", "Harness", true)
        .expect("resolve conflict");
    assert!(
        resolved
            .settings
            .iter()
            .find(|s| s.key == "Harness")
            .is_some_and(|s| s.conflict.is_none() && s.value.contains("codex"))
    );

    let toggled = served
        .set_standalone_homes("This computer", true)
        .expect("toggle standalone homes opt-in");
    assert!(toggled.standalone_homes);
}

fn studio_index(served: &Served) -> usize {
    served
        .devices()
        .devices
        .iter()
        .position(|device| {
            device
                .node
                .as_ref()
                .is_some_and(|node| node.0 == "node-studio")
        })
        .expect("studio device row")
}

fn maintain(
    served: &Served,
    device: orbist_protocol::cloud::Id,
    action: orbist_protocol::cloud::Action,
) -> orbist_protocol::cloud::Decision {
    served.settle();
    let reply = served
        .cloud_request(orbist_protocol::LocalRequest::Maintain(
            orbist_protocol::cloud::Change::new(
                &served.cloud().expect("cloud view"),
                orbist_protocol::cloud::MaintenanceRequest { device, action },
            ),
        ))
        .expect("maintain reply");
    let orbist_protocol::LocalReply::Maintenance(decision) = reply else {
        unreachable!("expected Maintenance decision");
    };
    decision
}

#[gpui::test]
fn live_n12_remote_pressure_maintenance_and_reclaim(cx: &mut TestAppContext) {
    use orbist_protocol::cloud::{Action, Id};

    let folder = tempfile::tempdir().expect("tempdir");
    let served = Served::new(folder.path(), Programs::none());
    let (home_transport, studio_transport, mut studio, legacy_node) = enroll(&served);

    let pressure = orbist_protocol::HealthReport {
        boot: 1,
        sequence: 1,
        observed: now_ms() / 1000,
        revision: 2,
        free_mib: 512,
        battery_percent: Some(15),
        external_power: false,
        celsius: 92,
        cores: 4,
        agents: 0,
        builds: 0,
        applied_revision: Some("2".to_owned()),
        last_verified_ms: Some(now_ms()),
    };
    studio.set_health(pressure.clone());
    let (home_transport, studio_transport, mut studio) = served.seed(move |coordinator| {
        run_exchange(
            coordinator,
            &home_transport,
            &mut studio,
            &studio_transport,
            Timestamp(now_ms()),
        );
        (home_transport, studio_transport, studio)
    });

    let cloud_view = served.cloud().expect("cloud view");
    let studio_id = *cloud_view
        .device_names
        .iter()
        .find_map(|(id, name)| (name == "node-studio").then_some(id))
        .expect("studio cloud id");
    let health_reply = served
        .cloud_request(orbist_protocol::LocalRequest::DeviceHealth(studio_id))
        .expect("health reply");
    let orbist_protocol::LocalReply::Health(health) = health_reply else {
        panic!("expected Health reply");
    };
    assert_eq!(health.agent_slots, 0);
    assert!(
        health.recommendation.contains("pressure")
            || health.recommendation.contains("Thermal")
            || health.recommendation.contains("battery"),
        "unexpected pressure recommendation: {}",
        health.recommendation
    );

    let (shell, visual_cx) = window(cx, &served);
    press(visual_cx, "enter");
    show_settings(
        &shell,
        visual_cx,
        SettingsTab::DeviceHealth(studio_index(&served)),
    );
    assert!(!seen(visual_cx, "Smart wake"));
    assert!(!seen(visual_cx, "Smart sleep"));

    let legacy_id = *cloud_view
        .device_names
        .iter()
        .find_map(|(id, name)| (name == &legacy_node.0).then_some(id))
        .expect("legacy cloud id");
    let decision = maintain(&served, legacy_id, Action::Reclaim(Id::default()));
    assert!(!decision.applied);
    assert!(decision.reason.contains("Unsupported"));

    let drain = maintain(&served, studio_id, Action::LimitConcurrency(0));
    assert!(drain.applied);
    let reclaim = Action::Reclaim(Id::new(7).expect("cache id"));
    let deferred = maintain(&served, studio_id, reclaim);
    assert!(!deferred.applied);
    assert!(deferred.reason.contains("Pressure"));

    studio.set_health(orbist_protocol::HealthReport {
        sequence: 2,
        observed: now_ms() / 1000,
        free_mib: 8192,
        battery_percent: Some(95),
        external_power: true,
        celsius: 40,
        ..pressure
    });
    served.seed(move |coordinator| {
        run_exchange(
            coordinator,
            &home_transport,
            &mut studio,
            &studio_transport,
            Timestamp(now_ms()),
        );
    });
    let pending = maintain(&served, studio_id, reclaim);
    assert!(pending.reason.contains("Pending"));
}

#[gpui::test]
fn live_n11_remote_setup_import_and_machine_memory(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("tempdir");
    let served = Served::new(folder.path(), Programs::none());
    let _ = enroll(&served);

    let cloud_view = served.cloud().expect("cloud view");
    let studio_id = *cloud_view
        .device_names
        .iter()
        .find_map(|(id, name)| (name == "node-studio").then_some(id))
        .expect("studio cloud id");

    let (shell, visual_cx) = window(cx, &served);
    press(visual_cx, "enter");
    show_settings(
        &shell,
        visual_cx,
        SettingsTab::DeviceHealth(studio_index(&served)),
    );
    assert_seen(visual_cx, &["Start setup"]);
    assert!(!seen(visual_cx, "Environment agent"));

    let started = served
        .cloud_request(orbist_protocol::LocalRequest::StartSetup(
            orbist_protocol::cloud::Change::new(
                &served.cloud().expect("cloud view"),
                orbist_protocol::cloud::SetupRequest {
                    device: studio_id,
                    template: orbist_protocol::cloud::Id::default(),
                    profile: orbist_protocol::cloud::Profile::Worker,
                },
            ),
        ))
        .expect("start remote setup");
    let orbist_protocol::LocalReply::Setup(session) = started else {
        panic!("expected Setup reply");
    };
    assert!(!session.ready);
    assert!(session.can_rollback);

    served.settle();
    let view2 = served.cloud().expect("cloud view after start");
    let resumed = served
        .cloud_request(orbist_protocol::LocalRequest::ResumeSetup(
            orbist_protocol::cloud::Change::new(&view2, session.id),
        ))
        .expect("resume setup");
    let orbist_protocol::LocalReply::Setup(session2) = resumed else {
        panic!("expected Setup reply after resume");
    };
    assert_ne!(
        session2.step_details,
        [] as [orbist_protocol::cloud::SetupStepView; 0]
    );

    served.settle();
    let view3 = served.cloud().expect("cloud view after resume");
    let rolled = served
        .cloud_request(orbist_protocol::LocalRequest::RollbackSetup(
            orbist_protocol::cloud::Change::new(&view3, session.id),
        ))
        .expect("rollback setup");
    let orbist_protocol::LocalReply::Setup(rolled_session) = rolled else {
        panic!("expected rolled back Setup reply");
    };
    assert_eq!(rolled_session.state, "Rolled back");

    verify_home_import(&served, folder.path());

    let push_off = served
        .cloud_request(orbist_protocol::LocalRequest::SetInventoryPush {
            device: orbist_protocol::cloud::Id::default(),
            opt_in: false,
        })
        .expect("push opt out");
    let orbist_protocol::LocalReply::Inventory(inv) = push_off else {
        panic!("expected Inventory reply");
    };
    assert!(!inv.push_opt_in);
}

fn verify_home_import(served: &Served, folder: &std::path::Path) {
    orbist_trace::skip!("Test assertions for preview and confirmed import");
    let import_src = folder.join("legacy-agent-home");
    std::fs::create_dir_all(import_src.join(".codex")).expect("codex dir");
    std::fs::write(import_src.join(".codex/config.toml"), "model = \"gpt-5\"\n")
        .expect("write config");
    std::fs::write(import_src.join("AGENTS.md"), "Keep edits small.\n").expect("write agents md");
    std::fs::write(
        import_src.join("secret.env"),
        "OPENAI_API_KEY=sk-test-secret\n",
    )
    .expect("write secret");
    let import_dest = folder.join("imported-home-dest");
    let preview = served
        .preview_import_home(import_src.to_str().unwrap(), true)
        .expect("preview import");
    assert!(
        preview
            .get("warning")
            .and_then(serde_json::Value::as_str)
            .is_some()
    );
    assert!(
        !import_dest.exists(),
        "preview must write nothing before explicit confirmation"
    );

    let applied = served
        .import_home(
            import_src.to_str().unwrap(),
            import_dest.to_str().unwrap(),
            true,
            true,
            false,
        )
        .expect("apply import after acknowledgement");
    assert_eq!(
        applied.get("applied").and_then(serde_json::Value::as_bool),
        Some(true)
    );
    assert!(import_dest.exists());
}

#[gpui::test]
fn live_n11_import_from_projects(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let served = Served::new(folder.path(), Programs::none());
    let source = folder.path().join("legacy");
    let destination = folder.path().join("new-home");
    let skills = source.join(".codex/skills");
    std::fs::create_dir_all(&skills).unwrap();
    std::fs::write(source.join(".codex/config.toml"), "model = 'gpt-5'").unwrap();
    std::fs::write(skills.join("secret.env"), "excluded").unwrap();
    for i in 0..8 {
        std::fs::write(skills.join(format!("{i}.md")), "skill").unwrap();
    }

    let (shell, cx) = window(cx, &served);
    press(cx, "enter");
    show_settings(&shell, cx, SettingsTab::Projects);
    cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(2800.0)));
    let input = "Source folder on this computer";
    let ack = "I understand the privacy risks";
    let file = ".codex/skills/0.md";
    click(cx, input);
    common::type_into(cx, source.to_str().unwrap());
    click(cx, "Preview");
    assert_seen(
        cx,
        &["expected a Git agent-home checkout", "Import disabled"],
    );
    click(cx, "Import agent-home: Mixed local installation");
    click(cx, "Preview");
    assert_seen(
        cx,
        &[
            file,
            "codex",
            "Tools (0)",
            "Items omitted: 1",
            "2 more",
            "Local settings and skills may contain private data or instructions. Review the selection before importing. Credentials, runtime state and links are excluded. Review files again before publishing.",
            "Import disabled",
        ],
    );
    assert!(!seen(cx, ".codex/skills/6.md"));
    assert!(!seen(cx, "Import"));
    click(cx, ack);
    assert!(seen(cx, "Import"));
    click(cx, "Import agent-home: Git checkout");
    assert!(!seen(cx, file));
    assert!(seen(cx, "Import disabled"));
    click(cx, "Import agent-home: Mixed local installation");
    click(cx, "Preview");
    assert!(seen(cx, "Import disabled"));
    click(cx, ack);
    click(cx, "Cancel");
    assert!(!seen(cx, file));
    click(cx, "Preview");
    assert!(seen(cx, "Import disabled"));
    click(cx, ack);
    click(cx, "New destination folder");
    common::type_into(cx, destination.to_str().unwrap());
    assert!(!destination.exists());
    click(cx, "Import");
    assert!(seen(cx, &format!("Imported to {}", destination.display())));
    assert_eq!(
        std::fs::read_to_string(destination.join(file)).unwrap(),
        "skill"
    );
    assert!(!destination.join(".codex/skills/secret.env").exists());

    click(cx, "Preview");
    click(cx, ack);
    click(cx, "Import");
    assert!(seen(
        cx,
        "choose a new destination outside imported directories"
    ));
    click(cx, input);
    common::type_into(cx, "x");
    assert!(!seen(cx, file));
    assert!(!seen(cx, ack));
    assert!(seen(cx, "Import disabled"));
}
