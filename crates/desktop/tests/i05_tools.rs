mod common;

use common::{
    assert_seen, assert_spoken, click, open_cards, open_rows, open_settings, press, primary_key,
    seen,
};
use gpui::TestAppContext;
use orbist_desktop::card::{Card, Chip, fact, primary};
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::flows::{Capability, PanelHost, PanelState, Sandbox};
use orbist_desktop::pages::SettingsTab;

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

#[gpui::test]
fn integrations_tell_programs_from_servers(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Integrations);
    assert_seen(
        cx,
        &[
            "GitHub: signed in as octo-example",
            "mcp-files: program the coordinator runs on home-server",
            "Team search: server at mcp.example.invalid",
            "Old computer tool",
        ],
    );
    let masked = "Command: ./tools/mcp-files --API_TOKEN=••••";
    assert!(!seen(cx, masked));
    click(cx, "mcp-files: Show command");
    assert_seen(cx, &[masked]);
    click(cx, "GitHub: Actions");
    assert_seen(cx, &["Merge pull requests: asks first"]);
    click(cx, "GitHub: Pause");
    assert_seen(cx, &["GitHub: Resume"]);
}

#[gpui::test]
fn github_tile_opens_the_forge_sign_in_without_prefilling_the_composer(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Integrations);
    click(cx, "Connect: GitHub");
    assert_seen(
        cx,
        &[
            "Waiting for sign-in…",
            "Sign-in link",
            "Device code",
            "Copy Device code",
            "Use existing gh login",
        ],
    );
    assert_eq!(
        shell.read_with(cx, orbist_desktop::ui::Shell::composer_text),
        ""
    );
    click(cx, "Use existing gh login");
    assert_seen(cx, &["GitHub: connected as octo-example", "Signed in"]);
    click(cx, "GitHub: Disconnect");
    assert!(!seen(cx, "GitHub: connected as octo-example"));
    click(cx, "Connect: GitLab");
    assert_eq!(
        shell.read_with(cx, orbist_desktop::ui::Shell::composer_text),
        "",
        "an unsupported forge is not handed to First Mate"
    );
}

#[gpui::test]
fn panels_cycle_their_visibility(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Panels);
    assert_seen(cx, &["Standup notes: right rail, Hidden"]);
    click(cx, "Standup notes: Hidden");
    assert_seen(cx, &["Standup notes: right rail, Shown"]);
    click(cx, "Reset to defaults: Reset");
    assert_seen(cx, &["Standup notes: right rail, Hidden"]);
}

#[gpui::test]
fn preview_card_wires_sandbox_blocking_host_capabilities(cx: &mut TestAppContext) {
    let (shell, cx) = open_cards(cx, vec![orbist_desktop::cases::prototype()]);
    click(cx, "Speed stop 2.6s");
    assert_seen(cx, &["Speed 2.6s"]);
    shell.update(cx, |shell, cx| {
        assert!(!shell.request_preview_capability(Capability::HostFiles, "read ~/.ssh", cx));
        assert!(!shell.request_preview_capability(Capability::Network, "fetch remote", cx));
        assert!(!shell.request_preview_capability(Capability::PrivilegedCommand, "sudo rm", cx));
    });
    assert_seen(
        cx,
        &[
            "Blocked: host files",
            "Blocked: network",
            "Blocked: privileged command",
        ],
    );
}

#[gpui::test]
fn automation_shows_heavy_load_hooks_and_macos_service_confirmation(cx: &mut TestAppContext) {
    use orbist_desktop::sources::{BackgroundService, HeavySummary};

    let workspace = FixtureWorkspace::every_state()
        .with_heavy(HeavySummary {
            allowlist: vec!["cargo test".to_owned(), "echo".to_owned()],
            cpu_percent: 72,
            ram_mib: 4096,
            last_command: Some("cargo test".to_owned()),
            last_succeeded: Some(true),
            hook_failure: Some("post-hook failed".to_owned()),
        })
        .with_background_service(BackgroundService {
            supported: true,
            authorized: true,
            note: "fseventsd background indexing can be restarted on macOS".to_owned(),
            last_action: None,
        });
    let (_, cx) = open_settings(cx, workspace, SettingsTab::Automation);
    assert_seen(
        cx,
        &[
            "Host load: CPU 72% · 4096 MiB",
            "Allowed commands: cargo test, echo",
            "cargo test: Hook: post-hook failed",
            "macOS fseventsd: fseventsd background indexing can be restarted on macOS",
            "Restart fseventsd",
        ],
    );
    assert!(!seen(cx, "Restart fseventsd on this Mac?"));

    click(cx, "Restart fseventsd");
    assert_seen(
        cx,
        &[
            "Restart fseventsd on this Mac?",
            "Confirm restart",
            "Cancel",
        ],
    );
    click(cx, "Cancel");
    assert!(!seen(cx, "Restart fseventsd on this Mac?"));

    click(cx, "Restart fseventsd");
    click(cx, "Confirm restart");
    assert!(!seen(cx, "Restart fseventsd on this Mac?"));
    assert_seen(
        cx,
        &[
            "macOS fseventsd: fseventsd background indexing can be restarted on macOS · fseventsd restarted",
        ],
    );
}

#[gpui::test]
fn automation_hides_fseventsd_restart_when_unauthorized_or_unsupported(cx: &mut TestAppContext) {
    use orbist_desktop::sources::BackgroundService;

    let unauthorized = FixtureWorkspace::every_state().with_background_service(BackgroundService {
        supported: true,
        authorized: false,
        note: "fseventsd restart requires authorization on macOS".to_owned(),
        last_action: None,
    });
    let (_, cx_unauth) = open_settings(cx, unauthorized, SettingsTab::Automation);
    assert_seen(
        cx_unauth,
        &["macOS fseventsd: fseventsd restart requires authorization on macOS"],
    );
    assert!(!seen(cx_unauth, "Restart fseventsd"));

    let unsupported = FixtureWorkspace::every_state().with_background_service(BackgroundService {
        supported: false,
        authorized: false,
        note: String::new(),
        last_action: None,
    });
    let (_, cx_linux) = open_settings(cx, unsupported, SettingsTab::Automation);
    assert!(!seen(cx_linux, "Restart fseventsd"));
}
