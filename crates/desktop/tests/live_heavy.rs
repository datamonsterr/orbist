#![allow(clippy::expect_used, clippy::unwrap_used)]
#![cfg(unix)]

mod common;

use std::rc::Rc;
use std::time::{Duration, Instant};

use common::served::Served;
use common::{assert_seen, click, open_with, press, show_settings, type_into};
use gpui::TestAppContext;
use orbist_desktop::live::LiveWorkspace;
use orbist_desktop::pages::SettingsTab;
use orbist_desktop::sources::DeviceSource;
use orbist_engine::execution::Programs;

#[gpui::test]
fn devices_run_and_stop_a_heavy_job_through_the_real_service(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let served = Served::new(folder.path(), Programs::none());
    let (shell, cx) = open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&served))));
    press(cx, "enter");
    show_settings(&shell, cx, SettingsTab::Devices);
    cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(2600.0)));

    served.seed(|coordinator| {
        let config = orbist_engine::work::HeavyConfig {
            allowlist: vec!["sleep 30".to_owned()],
            ..Default::default()
        };
        orbist_engine::work::set_heavy_config(coordinator, &config).expect("a saved allowlist");
    });
    let gate = served.heavy_gate().expect("a local heavy gate");
    assert!(gate.load.contains("% CPU"), "{}", gate.load);
    assert_seen(cx, &["Run heavy job"]);
    assert!(
        !common::seen(cx, "Stop heavy job"),
        "Stop appears only while a job runs"
    );

    click(cx, "Heavy command");
    type_into(cx, "sleep 30");
    click(cx, "Run heavy job");
    served.settle();
    show_settings(&shell, cx, SettingsTab::Devices);
    let gate = served.heavy_gate().expect("a local heavy gate");
    if let Some(reason) = gate.busy.as_deref().filter(|_| gate.running.is_none()) {
        // A loaded host holds the job; the refusal must be spelled out.
        let notice = gate.notice.expect("a refusal notice");
        assert!(notice.contains("machine is busy"), "{notice} / {reason}");
        return;
    }
    let (command, _) = gate.running.expect("the heavy job runs");
    assert!(command.contains("sleep 30"), "{command}");
    assert_eq!(gate.notice.as_deref(), Some("Started"));
    assert_seen(cx, &["Stop heavy job"]);

    click(cx, "Stop heavy job");
    served.settle();
    let until = Instant::now() + Duration::from_secs(10);
    let last = loop {
        let gate = served.heavy_gate().expect("a local heavy gate");
        if gate.running.is_none() {
            break gate.last.expect("the stopped job is reported");
        }
        assert!(Instant::now() < until, "the stop never took effect");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(last.starts_with("Stopped"), "{last}");
}
