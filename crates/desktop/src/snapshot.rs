use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context as _, bail};
use gpui::{AppContext, Context, HeadlessAppContext, Window, px, size};
use gpui_component::Root;

use crate::assets::{Assets, load_fonts};
use crate::card::Card;
use crate::cases;
use crate::deck::CardView;
use crate::fixture::FixtureWorkspace;
use crate::keys::Command;
use crate::model::ServiceNotice;
use crate::pages::{Intent, SettingsTab};
use crate::session::{Overlay, Panel, Stage};
use crate::ui::{self, Motion, Shell};

type Prepare = fn(&mut Shell, &mut Window, &mut Context<Shell>);

struct State {
    workspace: FixtureWorkspace,
    motion: Motion,
    reduce_motion: bool,
    overlay: Option<Overlay>,
    prepare: Option<Prepare>,
    tab: Option<SettingsTab>,
}

fn main_state() -> State {
    State {
        workspace: FixtureWorkspace::every_state(),
        motion: Motion::Frozen(0.35),
        reduce_motion: false,
        overlay: None,
        prepare: None,
        tab: None,
    }
}

fn open(overlay: Overlay) -> State {
    State {
        overlay: Some(overlay),
        ..main_state()
    }
}

fn cards(cards: Vec<Card>, prepare: Option<Prepare>) -> State {
    State {
        workspace: FixtureWorkspace::with_cards(cards),
        prepare,
        ..open(Overlay::Cards)
    }
}

fn prepared(prepare: Prepare) -> State {
    State {
        prepare: Some(prepare),
        ..main_state()
    }
}

fn light(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    shell.run_setting(&Intent::Theme(1), window, cx);
}

fn card_state(name: &str) -> Option<State> {
    Some(match name {
        "stack-open" => open(Overlay::Cards),
        "cards-list" => State {
            prepare: Some(|shell, window, cx| {
                shell.put_aside(window, cx);
                shell.show_cards_as(CardView::List, window, cx);
            }),
            ..open(Overlay::Cards)
        },
        "cards-conversation" => State {
            prepare: Some(|shell, window, cx| {
                shell.choose(0, cx);
                shell.show_cards_as(CardView::Conversation, window, cx);
            }),
            ..open(Overlay::Cards)
        },
        "card-attention" => cards(vec![cases::allowance(), cases::sign_in()], None),
        "card-attention-sign-in" => cards(vec![cases::sign_in()], None),
        "card-attention-error" => cards(vec![cases::turn_failed()], None),
        "card-attention-stalled" => cards(vec![cases::stalled()], None),
        "card-action" => cards(vec![cases::required_action(), cases::consent()], None),
        "card-merge" => cards(vec![cases::merge()], None),
        "card-guide" => cards(vec![cases::questions()], None),
        "card-tradeoff" => cards(vec![cases::tradeoff()], None),
        "card-preview" => cards(vec![cases::prototype()], None),
        "card-note" => cards(cases::notes(), None),
        _ => return None,
    })
}

fn settings_tab(name: &str) -> Option<SettingsTab> {
    orbist_trace::skip!("Maps a snapshot name to a settings page");
    Some(match name {
        "settings-appearance" => SettingsTab::Appearance,
        "settings-panels" => SettingsTab::Panels,
        "settings-projects" => SettingsTab::Projects,
        "settings-project-page" => SettingsTab::ProjectPage(2),
        "settings-intelligence" => SettingsTab::Intelligence,
        "settings-models" | "settings-models-system1" => SettingsTab::Models,
        "settings-usage" | "settings-usage-savings" => SettingsTab::Usage,
        "settings-runbooks" => SettingsTab::Runbooks,
        "settings-automation" => SettingsTab::Automation,
        "settings-automation-rule" => SettingsTab::AutomationRule(0),
        "settings-integrations" => SettingsTab::Integrations,
        "settings-secrets" => SettingsTab::Secrets,
        "settings-devices" => SettingsTab::Devices,
        "settings-personal-cloud" => SettingsTab::PersonalCloud,
        "settings-device-health" => SettingsTab::DeviceHealth(1),
        "settings-phone-detail" => SettingsTab::DeviceHealth(4),
        "settings-devices-long" => SettingsTab::Devices,
        "settings-limits-long" => SettingsTab::Limits,
        "card-machine-setup" => SettingsTab::MachineSetup(1),
        "settings-observe" => SettingsTab::Observe,
        _ => return None,
    })
}

fn as_drawn(tab: SettingsTab) -> Option<Intent> {
    Some(match tab {
        SettingsTab::Intelligence => Intent::Menu("menu Codex · Work".to_owned()),
        SettingsTab::Devices => Intent::Menu("menu home-server".to_owned()),
        SettingsTab::Integrations => Intent::ShowActions("GitHub".to_owned()),
        _ => return None,
    })
}

fn desktop_state(name: &str) -> Option<State> {
    const KEY: &str = "8EFWkwRUSVi7RgBFS1yFCW4IYc7WecS4kVEHjiuVShA";
    if name == "connect-desktop" {
        let mut workspace = FixtureWorkspace::first_run();
        workspace.desktop_key = Some(KEY.to_owned());
        return Some(State {
            workspace,
            prepare: Some(|shell, window, cx| shell.move_item(1, window, cx)),
            ..main_state()
        });
    }
    if name == "allow-desktop" {
        let state = open(Overlay::Settings);
        state
            .workspace
            .settings_data
            .devices
            .borrow_mut()
            .requests
            .push(orbist_protocol::DesktopRequest {
                id: "sample".to_owned(),
                fingerprint: KEY.to_owned(),
                role: orbist_protocol::Role::Worker,
            });
        return Some(State {
            prepare: Some(|shell, window, cx| {
                shell.show_settings(SettingsTab::Devices, window, cx);
            }),
            ..state
        });
    }
    None
}

fn record_state(name: &str) -> State {
    let mut state = prepared(|shell, window, cx| {
        shell.show_stage(Stage::Record("ORB-26".to_owned()), window, cx);
    });
    if name == "stage-recovery" {
        state.workspace.recovery = Some(orbist_protocol::RecoveryView {
            confirmed_at: Some(1_900_000_000_000),
            behind_ms: 0,
            lag_ms: Some(12_000),
            misses: 1,
            restored_from: Some(1_899_999_940_000),
        });
    }
    state
}

fn settings_state(name: &str) -> Option<State> {
    orbist_trace::skip!("Builds a static settings snapshot state");
    if name == "settings-appearance-light" {
        return Some(State {
            tab: Some(SettingsTab::Appearance),
            prepare: Some(light),
            ..open(Overlay::Settings)
        });
    }
    if name == "settings-devices-invite" {
        return Some(State {
            tab: Some(SettingsTab::Devices),
            prepare: Some(|shell, window, cx| {
                shell.run_setting(&Intent::InvitePhone, window, cx);
            }),
            ..open(Overlay::Settings)
        });
    }
    if let Some(tab) = settings_tab(name) {
        let mut state = open(Overlay::Settings);
        state.tab = Some(tab);
        match tab {
            SettingsTab::PersonalCloud => state.workspace = FixtureWorkspace::managed(),
            SettingsTab::DeviceHealth(_) | SettingsTab::MachineSetup(_) => {
                state.workspace = FixtureWorkspace::sample();
            }
            _ => {}
        }
        if name.ends_with("-long") {
            state.workspace = FixtureWorkspace::crowded();
        }
        return Some(state);
    }
    None
}

fn state(name: &str) -> anyhow::Result<State> {
    orbist_trace::skip!("Selects a static snapshot fixture without network access");
    if let Some(state) = card_state(name)
        .or_else(|| desktop_state(name))
        .or_else(|| settings_state(name))
    {
        return Ok(state);
    }
    Ok(match name {
        "main-rest" => main_state(),
        "top-bar" => prepared(|shell, window, cx| {
            shell.open_toolbar(crate::ui::top_bar::Menu::Mates, window, cx);
        }),
        "update-available" => prepared(|shell, _, _| shell.preview_update()),
        "main-rest-light" => prepared(light),
        "service-notice" => State {
            workspace: FixtureWorkspace::every_state().with_service(ServiceNotice {
                text: tr!(
                    "Could not join your tailnet: {reason}. Running on this computer only.",
                    reason = "tailscale is logged out"
                )
                .to_owned(),
                retry: true,
                reconnect: false,
                pauses: Vec::new(),
            }),
            ..main_state()
        },
        "service-retry-confirm" => State {
            workspace: FixtureWorkspace::every_state().with_service(ServiceNotice {
                text: String::new(),
                retry: true,
                reconnect: false,
                pauses: vec!["payments-api".to_owned(), "release-notes".to_owned()],
            }),
            prepare: Some(|shell, _, cx| shell.retry_service(cx)),
            ..main_state()
        },
        "main-reduced-motion" => State {
            motion: Motion::Live,
            reduce_motion: true,
            ..main_state()
        },
        "search-open" => open(Overlay::Search),
        "search-refused" => State {
            workspace: FixtureWorkspace::greeting(),
            prepare: Some(|shell, window, cx| shell.search_for("stop", window, cx)),
            ..open(Overlay::Search)
        },
        "first-run" => State {
            workspace: FixtureWorkspace::first_run_reference(),
            ..main_state()
        },
        "sign-in" => State {
            workspace: FixtureWorkspace::first_run(),
            ..main_state()
        },
        "settings-general" => open(Overlay::Settings),
        "settings-keyboard" => State {
            prepare: Some(|shell, window, cx| {
                shell.show_keyboard_page(cx);
                let remapped = shell.record_key(Command::PutAside, "ctrl-shift-m", window, cx);
                debug_assert_eq!(remapped, Ok(()));
            }),
            ..open(Overlay::Settings)
        },
        "stage-board" => prepared(|shell, window, cx| shell.show_stage(Stage::Board, window, cx)),
        "stage-record" | "stage-recovery" => record_state(name),
        "stage-browser" => {
            prepared(|shell, window, cx| shell.show_stage(Stage::Browser, window, cx))
        }
        "stage-knowledge" => {
            prepared(|shell, window, cx| shell.show_stage(Stage::Knowledge, window, cx))
        }
        "stage-viewer" => cards(
            vec![cases::evidence_card()],
            Some(|shell, window, cx| shell.show_stage(Stage::Viewer(0), window, cx)),
        ),
        "greeting" => State {
            workspace: FixtureWorkspace::greeting(),
            ..main_state()
        },
        "panel-tasks" => prepared(|shell, _, cx| shell.toggle_panel(Panel::Tasks, cx)),
        _ => bail!("unknown fixture state {name}"),
    })
}

pub fn capture(name: &str, output: &Path, width: f32, height: f32) -> anyhow::Result<()> {
    let state = state(name)?;
    let platform = gpui_platform::current_platform(true);
    let mut cx = HeadlessAppContext::with_platform(
        platform.text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    cx.update(|cx| {
        load_fonts(cx)?;
        ui::init(cx);
        cx.set_reduce_motion(state.reduce_motion);
        anyhow::Ok(())
    })?;
    let window = cx.open_window(size(px(width), px(height)), |window, cx| {
        let view = cx.new(|cx| Shell::new(Rc::new(state.workspace), state.motion, window, cx));
        view.update(cx, |view, cx| {
            if let Some(overlay) = state.overlay {
                view.open_overlay(overlay, window, cx);
            } else {
                view.sync_focus(window, cx);
            }
            if let Some(prepare) = state.prepare {
                prepare(view, window, cx);
            }
            if let Some(tab) = state.tab {
                view.show_settings(tab, window, cx);
                if let Some(intent) = as_drawn(tab) {
                    view.run_setting(&intent, window, cx);
                }
            }
        });
        cx.new(|cx| Root::new(view, window, cx))
    })?;
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.activate_window();
        window.draw(cx).clear(cx);
    })?;
    cx.run_until_parked();
    let image = cx.capture_screenshot(window.into())?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    image
        .save(output)
        .with_context(|| format!("cannot write {}", output.display()))
}
