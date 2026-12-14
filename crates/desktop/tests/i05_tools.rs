mod common;

use common::{assert_seen, assert_spoken, open_cards, open_rows, press, primary_key, seen};
use gpui::TestAppContext;
use orbist_desktop::card::{Card, Chip, fact, primary};
use orbist_desktop::flows::{Capability, PanelHost, PanelState, Sandbox};

#[gpui::test]
fn show_mcp_location(cx: &mut TestAppContext) {
    let card = Card::new("mcp", Chip::Note, "Coordinator tools", "Devices")
        .rows(
            "Programs",
            vec![
                fact("Program", "runs on the build host"),
                fact("Addresses", "server on this computer"),
                fact("Older computer", "linear tools"),
            ],
        )
        .detail("Command", &["npx linear-mcp --API_TOKEN=abc123"])
        .action(primary("Got it"));
    let (shell, cx) = open_cards(cx, vec![card]);
    assert_seen(
        cx,
        &[
            "Program: runs on the build host",
            "Addresses: server on this computer",
        ],
    );
    assert!(!seen(cx, "Location: unknown"));
    assert!(!seen(cx, "npx linear-mcp --API_TOKEN=••••"));
    cx.update(|_, cx| shell.update(cx, |shell, cx| shell.toggle_detail(0, cx)));
    assert_seen(cx, &["npx linear-mcp --API_TOKEN=••••"]);
}

#[gpui::test]
fn manage_custom_panels(cx: &mut TestAppContext) {
    let mut host = PanelHost::default();
    host.mount("Batches", true);
    host.mount("Release notes", false);
    host.hide("Release notes", true);
    assert!(host.invoke("Release notes", "publish"));
    host.set_state("Release notes", PanelState::Paused);
    assert!(!host.invoke("Release notes", "publish"));
    host.set_state("Release notes", PanelState::Stopped);
    assert!(!host.invoke("Release notes", "publish"));
    host.set_state("Release notes", PanelState::Running);
    assert!(host.invoke("Release notes", "publish"));
    let panel = host
        .panels
        .iter()
        .find(|panel| panel.name == "Release notes");
    assert!(panel.is_some_and(|panel| panel.hidden && panel.position == 1));
    assert!(panel.is_some_and(|panel| panel.log.len() == 6));
    host.remove("Batches");
    host.remove("Release notes");
    assert_eq!(host.panels.len(), 1, "built-in panels stay");
    let rows: Vec<_> = host
        .panels
        .iter()
        .map(|panel| fact(&panel.name, panel.state.name()))
        .collect();
    let (_, cx) = open_rows(cx, "Your panels", rows.clone());
    assert_spoken(cx, &rows);
    press(cx, &primary_key("k"));
}

#[gpui::test]
fn sandbox_preview(cx: &mut TestAppContext) {
    let mut sandbox = Sandbox::new(&["set speed"]);
    assert!(sandbox.request(Capability::CardAction, "set speed"));
    assert!(!sandbox.request(Capability::CardAction, "publish"));
    for capability in [
        Capability::HostFiles,
        Capability::Network,
        Capability::PrivilegedCommand,
    ] {
        assert!(!sandbox.request(capability, "set speed"));
    }
    assert_eq!(sandbox.ran, ["set speed"]);
    let rows: Vec<_> = sandbox.notice().iter().map(|line| fact(line, "")).collect();
    let (_, cx) = open_rows(cx, "Preview", rows.clone());
    assert_spoken(cx, &rows);
}
