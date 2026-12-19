#![allow(clippy::expect_used)]

mod common;

use common::{assert_seen, click, open_settings, show_settings};
use gpui::TestAppContext;
use orbist_desktop::{fixture::FixtureWorkspace, pages::SettingsTab};

#[gpui::test]
fn edit_decisions(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Models);
    assert_seen(
        cx,
        &[
            "System 1 & Decisions",
            "Computer · studio-mac",
            "Applied revision 4",
            "Enable System 1, off",
        ],
    );
    click(
        cx,
        "Decision & extraction chain: Clef → Clairic → Jev → Cheapest slotted",
    );
    click(
        cx,
        "Decision & extraction chain option: Jev → Clef → Cheapest slotted",
    );
    click(cx, "Standalone CLI hooks, on");
    show_settings(&shell, cx, SettingsTab::Usage);
    show_settings(&shell, cx, SettingsTab::Models);
    assert_seen(
        cx,
        &[
            "Decision & extraction chain: Jev → Clef → Cheapest slotted",
            "Applied revision 4 · Pending revision 6",
            "Applied chain · Clef → Clairic → Jev → Cheapest slotted",
            "Standalone CLI hooks, off",
            "Hidden skill routing, on",
            "Tool-output compression, on",
            "MCP tool-list pruning, on",
            "Terse instruction preset, off",
        ],
    );
    for (label, was, now) in [
        ("Hidden skill routing", "on", "off"),
        ("Tool-output compression", "on", "off"),
        ("MCP tool-list pruning", "on", "off"),
        ("Terse instruction preset", "off", "on"),
    ] {
        click(cx, &format!("{label}, {was}"));
        assert_seen(cx, &[&format!("{label}, {now}")]);
    }
}

#[gpui::test]
fn edit_by_keyboard(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Models);
    for key in ["tab", "tab", "tab", "tab", "tab", "enter"] {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        common::press(cx, key);
    }
    assert_seen(
        cx,
        &[
            "Enable System 1, on",
            "Applied revision 4 · Pending revision 5",
        ],
    );
}

#[cfg(unix)]
mod recorded {
    use std::io::{self, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};

    use gpui::TestAppContext;
    use orbist_desktop::live::{Home, LiveWorkspace};
    use orbist_desktop::pages::SettingsTab;
    use orbist_domain::projects::NavigationTarget;
    use orbist_engine::execution::Programs;
    use orbist_protocol::{LocalReply, LocalRequest, LocalView, MachineView};
    use orbist_system1::{Config, Overrides, Scope, Snapshot, Target, resolve};

    use crate::common::{assert_seen, click, open_with, press, served::Served, show_settings};

    struct RecordedServer {
        socket: std::path::PathBuf,
        thread: Option<JoinHandle<()>>,
    }

    impl RecordedServer {
        fn start(dir: &Path, initial: Snapshot, view: LocalView) -> Self {
            let socket = dir.join("local.sock");
            let listener = UnixListener::bind(&socket).expect("bind recorded socket");
            let state = Arc::new(Mutex::new(initial));
            let thread = thread::spawn(move || {
                for incoming in listener.incoming() {
                    let Ok(mut stream) = incoming else {
                        break;
                    };
                    let Ok(request) = read_frame(&mut stream) else {
                        continue;
                    };
                    if matches!(request, LocalRequest::Shutdown) {
                        write_frame(&mut stream, &LocalReply::Done).ok();
                        break;
                    }
                    if matches!(request, LocalRequest::Watch) {
                        continue;
                    }
                    let reply = match request {
                        LocalRequest::View => LocalReply::View(Box::new(view.clone())),
                        LocalRequest::Records { .. } => LocalReply::Records { records: vec![] },
                        LocalRequest::ReadSystem1 { .. } => {
                            let snap = state.lock().expect("state lock").clone();
                            LocalReply::System1(snap)
                        }
                        LocalRequest::EditSystem1 {
                            revision,
                            computer_revision,
                            overrides,
                            ..
                        } => {
                            let mut snap = state.lock().expect("state lock");
                            if snap.revision != revision
                                || snap.computer_revision != computer_revision
                            {
                                LocalReply::System1Conflict(snap.clone())
                            } else {
                                snap.revision += 1;
                                snap.overrides = overrides;
                                LocalReply::System1(snap.clone())
                            }
                        }
                        _ => LocalReply::Done,
                    };
                    write_frame(&mut stream, &reply).ok();
                }
            });
            Self {
                socket,
                thread: Some(thread),
            }
        }
    }

    impl Drop for RecordedServer {
        fn drop(&mut self) {
            if let Ok(mut stream) = UnixStream::connect(&self.socket) {
                write_frame(&mut stream, &LocalRequest::Shutdown).ok();
                read_frame_reply(&mut stream).ok();
            }
            if let Some(thread) = self.thread.take() {
                thread.join().ok();
            }
        }
    }

    fn read_frame(stream: &mut UnixStream) -> io::Result<LocalRequest> {
        let mut len = [0; 4];
        stream.read_exact(&mut len)?;
        let mut buf = vec![0; u32::from_be_bytes(len) as usize];
        stream.read_exact(&mut buf)?;
        serde_json::from_slice(&buf).map_err(io::Error::other)
    }

    fn read_frame_reply(stream: &mut UnixStream) -> io::Result<LocalReply> {
        let mut len = [0; 4];
        stream.read_exact(&mut len)?;
        let mut buf = vec![0; u32::from_be_bytes(len) as usize];
        stream.read_exact(&mut buf)?;
        serde_json::from_slice(&buf).map_err(io::Error::other)
    }

    fn write_frame<T: serde::Serialize>(stream: &mut UnixStream, msg: &T) -> io::Result<()> {
        let body = serde_json::to_vec(msg).map_err(io::Error::other)?;
        let len = u32::try_from(body.len()).map_err(io::Error::other)?;
        stream.write_all(&len.to_be_bytes())?;
        stream.write_all(&body)
    }

    fn recorded_view() -> LocalView {
        LocalView {
            fleet: orbist_protocol::fleet::View::default(),
            cloud: None,
            selected: NavigationTarget::Global,
            mates: vec![],
            cards: vec![],
            notices: vec![],
            runs: vec![],
            approvals: vec![],
            turns: vec![],
            decisions: vec![],
            logins: vec![],
            machines: vec![MachineView {
                name: "studio-mac".into(),
                drivers: vec![
                    "claude 1.0.0".into(),
                    "codex 0.1.0".into(),
                    "opencode 0.2.0".into(),
                ],
            }],
            sign_ins: vec![],
            forge_sign_ins: vec![],
            forge: None,
            workspace: String::new(),
            workspaces: Vec::new(),
            knowledge: Vec::new(),
            collections: Vec::new(),
            artifacts: Vec::new(),
            suggestions: Vec::new(),
            preferences: Vec::new(),
            pinned_notes: vec![],
        }
    }

    fn initial_snapshot() -> Snapshot {
        let effective = Config {
            enabled: true,
            chain: vec![
                Target::CloudflareClef,
                Target::CloudflareClairic,
                Target::OpenRouterJev,
                Target::CheapestSlotted,
            ],
            limits: Config::default().limits,
            tiers: false,
            skills: true,
            compress: true,
            extract: false,
            prune: true,
            terse: false,
            standalone: true,
        };
        let overrides = Overrides {
            chain: Some(effective.chain.clone()),
            skills: Some(true),
            compress: Some(true),
            prune: Some(true),
            terse: Some(false),
            standalone: Some(true),
            ..Overrides::default()
        };
        assert!(resolve(&Config::default(), &overrides).is_ok());
        Snapshot {
            scope: Scope::Computer {
                machine: "studio-mac".into(),
            },
            revision: 4,
            applied_revision: 4,
            computer_revision: 4,
            overrides,
            effective,
        }
    }

    pub(super) fn edit_decisions_over_recorded_api(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let _server = RecordedServer::start(dir.path(), initial_snapshot(), recorded_view());
        {
            let home = Home::connect(&dir.path().join("client1"), dir.path()).expect("connect");
            home.set_system1_scope(Scope::Computer {
                machine: "studio-mac".into(),
            });
            home.settle();
            let (shell, cx) = open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home))));
            press(cx, "enter");
            show_settings(&shell, cx, SettingsTab::Models);
            cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(2400.0)));
            assert_seen(
                cx,
                &[
                    "System 1 & Decisions",
                    "Computer · studio-mac",
                    "Applied revision 4",
                    "CLI coverage · Claude, Codex, OpenCode",
                ],
            );
            click(
                cx,
                "Decision & extraction chain: Clef → Clairic → Jev → Cheapest slotted",
            );
            click(
                cx,
                "Decision & extraction chain option: Jev → Clef → Cheapest slotted",
            );
            click(cx, "Standalone CLI hooks, on");
            show_settings(&shell, cx, SettingsTab::Usage);
            show_settings(&shell, cx, SettingsTab::Models);
            assert_seen(
                cx,
                &[
                    "Decision & extraction chain: Jev → Clef → Cheapest slotted",
                    "Applied revision 4 · Pending revision 6",
                    "Applied chain · Clef → Clairic → Jev → Cheapest slotted",
                    "Standalone CLI hooks, off",
                    "Hidden skill routing, on",
                    "Tool-output compression, on",
                    "MCP tool-list pruning, on",
                    "Terse instruction preset, off",
                ],
            );
            drop(shell);
            cx.update(|window, _| window.remove_window());
            cx.run_until_parked();
        }
        let reopened = Home::connect(&dir.path().join("client2"), dir.path()).expect("reconnect");
        reopened.set_system1_scope(Scope::Computer {
            machine: "studio-mac".into(),
        });
        reopened.settle();
        let (shell, cx) = open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&reopened))));
        press(cx, "enter");
        show_settings(&shell, cx, SettingsTab::Models);
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(2400.0)));
        assert_seen(
            cx,
            &[
                "Decision & extraction chain: Jev → Clef → Cheapest slotted",
                "Applied revision 4 · Pending revision 6",
                "Applied chain · Clef → Clairic → Jev → Cheapest slotted",
                "Standalone CLI hooks, off",
                "Hidden skill routing, on",
                "Tool-output compression, on",
                "MCP tool-list pruning, on",
                "Terse instruction preset, off",
            ],
        );
    }

    #[gpui::test]
    fn edit_decisions_over_embedded_service(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let served = Served::new(dir.path(), Programs::none());
        served.settle();
        let (shell, cx) = open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&served))));
        press(cx, "enter");
        show_settings(&shell, cx, SettingsTab::Models);
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(2400.0)));
        assert_seen(
            cx,
            &[
                "System 1 & Decisions",
                "Computer · embedded",
                "Applied revision 0",
                "Decision & extraction chain: Cheapest slotted",
                "Hidden skill routing, off",
                "Standalone CLI hooks, off",
            ],
        );
        click(cx, "Enable System 1, off");
        assert_seen(
            cx,
            &[
                "System 1 requires an available API token for a configured provider",
                "Enable System 1, off",
                "Applied revision 0",
            ],
        );
        click(cx, "Decision & extraction chain: Cheapest slotted");
        click(
            cx,
            "Decision & extraction chain option: Jev → Clef → Cheapest slotted",
        );
        click(cx, "Hidden skill routing, off");
        show_settings(&shell, cx, SettingsTab::Usage);
        show_settings(&shell, cx, SettingsTab::Models);
        assert_seen(
            cx,
            &[
                "Decision & extraction chain: Jev → Clef → Cheapest slotted",
                "Applied revision 2",
                "Hidden skill routing, on",
                "Standalone CLI hooks, off",
            ],
        );
    }
}

#[cfg(unix)]
#[gpui::test]
fn edit_decisions_live(cx: &mut TestAppContext) {
    recorded::edit_decisions_over_recorded_api(cx);
}
