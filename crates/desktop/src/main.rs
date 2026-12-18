use std::ffi::OsString;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::Context as _;
use gpui::{AppContext, Bounds, Global, WindowBounds, WindowOptions, px, size};
use gpui_component::{Root, TitleBar};
use orbist_desktop::announce;
use orbist_desktop::assets::{Assets, load_fonts};
use orbist_desktop::brand;
use orbist_desktop::live::{self, Home, LiveWorkspace};
use orbist_desktop::os_motion::reduced_motion;
use orbist_desktop::sources::AutomationSource;
use orbist_desktop::tray::TrayAction;
use orbist_desktop::ui::{self, Motion, Shell};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

struct Tray {
    _icon: TrayIcon,
}

impl Global for Tray {}

fn menu(automation: &MenuItem) -> anyhow::Result<Menu> {
    orbist_trace::skip!("Build native tray menu before installation");
    let menu = Menu::new();
    let item = |action: TrayAction| MenuItem::with_id(action.id(), action.label(), true, None);
    menu.append(&item(TrayAction::Open))?;
    menu.append(automation)?;
    menu.append(&item(TrayAction::Quit))?;
    Ok(menu)
}

fn chosen(
    home: Rc<Home>,
    item: MenuItem,
    mut displayed: TrayAction,
) -> impl FnMut() -> Option<TrayAction> {
    orbist_trace::skip!("Tray polling dispatches traced shell commands");
    move || {
        if let Ok(event) = MenuEvent::receiver().try_recv() {
            let action = TrayAction::from_id(&event.id.0)?;
            return Some(if action == TrayAction::PauseAll {
                displayed
            } else {
                action
            });
        }
        let action = TrayAction::automation(home.all_paused());
        if displayed != action {
            item.set_text(action.label());
            displayed = action;
        }
        None
    }
}

fn tray(automation: &MenuItem) -> anyhow::Result<TrayIcon> {
    orbist_trace::skip!("Tray installation result recorded by the caller");
    let template = brand::tray_icon(32, [233, 238, 248]).context("cannot draw the icon")?;
    let (width, height) = template.dimensions();
    let icon = Icon::from_rgba(template.into_raw(), width, height)?;
    let builder = TrayIconBuilder::new()
        .with_tooltip("Orbist")
        .with_menu(Box::new(menu(automation)?));
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(icon);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.with_icon(icon);
    Ok(builder.build()?)
}

const USAGE: &str = "Usage: orbist [--debug] [--headless [ARGS...]] | --version | --snapshot <state> <output.png> <width> <height> | --help

Options:
  clean [--yes] [--dry-run]      Reset local Orbist data
  uninstall [--yes] [--dry-run]  Reset and remove this installation
  --debug      Write a local debug trace
  --headless   Run without the window as a coordinator, worker or other node
               (run `orbist --headless --help` for the subcommands)
  --version    Print the version
  --snapshot   Render a state to a PNG: --snapshot <state> <output.png> <width> <height>
  --help       Print this help

LAN pairing: orbist --headless coordinator --node lan --name desk --bind <LAN_IP>
Run the printed orbist worker --join <code> on the worker or scan the terminal QR.
Codes expire in 10 minutes and work once. Use --join - or --join-file PATH for tokens.";

fn run_window(home: Rc<Home>) {
    home.sync_retention();
    gpui_platform::application().with_assets(Assets).run(|cx| {
        if let Err(error) = load_fonts(cx) {
            orbist_trace::event!("desktop.fonts_failed", "error": format!("{error:#}"));
            orbist_trace::err!("Cannot load the embedded fonts: {error}");
        }
        ui::init(cx);
        cx.set_reduce_motion(reduced_motion());
        let bounds = Bounds::centered(None, size(px(1440.0), px(900.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitleBar::title_bar_options()),
            window_decorations: Some(gpui::WindowDecorations::Client),
            icon: brand::app_icon(256).map(Arc::new),
            app_id: Some("orbist".to_owned()),
            ..Default::default()
        };
        let displayed = TrayAction::automation(home.all_paused());
        let automation =
            MenuItem::with_id(TrayAction::PauseAll.id(), displayed.label(), true, None);
        let next_action = chosen(home.clone(), automation.clone(), displayed);
        let opened = cx.open_window(options, |window, cx| {
            let shell = cx.new(|cx| {
                Shell::new(
                    Rc::new(LiveWorkspace::new(home.clone())),
                    Motion::Live,
                    window,
                    cx,
                )
            });
            shell.update(cx, |shell, cx| {
                shell.sync_focus(window, cx);
                shell.watch_tray(next_action, window, cx);
                shell.watch_runs(window, cx);
                shell.watch_updates(home, cx);
                let (post, clicked) = announce::notifier();
                shell.watch_notices(orbist_desktop::audio::chime, post, clicked, window, cx);
            });
            cx.new(|cx| Root::new(shell, window, cx))
        });
        match tray(&automation) {
            Ok(tray) => {
                orbist_trace::event!("desktop.tray_ready");
                cx.set_global(Tray { _icon: tray });
            }
            Err(error) => {
                orbist_trace::event!("desktop.tray_failed", "error": format!("{error:#}"));
                orbist_trace::err!("Cannot show the tray icon: {error:#}");
            }
        }
        cx.spawn(async move |cx| match opened.await {
            Ok(_) => orbist_trace::event!("desktop.window_opened"),
            Err(error) => {
                orbist_trace::event!("desktop.window_failed", "error": error.to_string());
                orbist_trace::err!("Cannot open the window: {error}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            orbist_trace::event!("desktop.window_closed");
            cx.quit();
        })
        .detach();
        cx.activate(true);
    });
}

fn target_running_window(rest: &mut Vec<OsString>) {
    orbist_trace::skip!(
        "Routing happens before debug startup and may include a private state path"
    );
    if !rest.iter().any(|argument| argument == "--state")
        && let Ok(folder) = live::data_dir()
        && live::answers(&folder)
    {
        rest.extend(["--state".into(), folder.into()]);
    }
}

fn main() -> ExitCode {
    let mut raw: Vec<OsString> = std::env::args_os().collect();
    if let Some(code) = orbist_headless::dispatch(&raw, live::data_dir().ok()) {
        return code;
    }
    if raw.get(1).is_some_and(|arg| arg == "worker") {
        return orbist_headless::start(&["--headless"], raw);
    }
    if let Some(index) = orbist_headless::headless_command(&mut raw) {
        if ["request-desktop", "allow-desktop", "forget-desktop"]
            .iter()
            .any(|name| raw[index] == *name)
        {
            target_running_window(&mut raw);
        }
        return orbist_headless::start(&["--headless"], raw);
    }
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--version"] => {
            orbist_trace::out!("orbist {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["--help" | "-h"] => {
            orbist_trace::out!("{USAGE}");
            ExitCode::SUCCESS
        }
        [] | ["--debug"] => {
            let debug = arguments.len() == 1;
            let _trace = if debug {
                match orbist_trace::start("desktop") {
                    Ok(guard) => Some(guard),
                    Err(error) => {
                        orbist_trace::err!("Cannot start debug trace: {error}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                None
            };
            orbist_trace::event!("desktop.starting");
            match live::data_dir().and_then(|folder| Home::open(&folder)) {
                Ok(home) => {
                    run_window(home);
                    orbist_trace::event!("desktop.exited");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    orbist_trace::event!("desktop.start_failed", "error": format!("{error:#}"));
                    orbist_trace::err!("Cannot open the Orbist home: {error:#}");
                    ExitCode::FAILURE
                }
            }
        }
        #[cfg(feature = "snapshot")]
        ["--snapshot", state, output, width, height] => snapshot(state, output, width, height),
        _ => {
            orbist_trace::err!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(feature = "snapshot")]
fn snapshot(state: &str, output: &str, width: &str, height: &str) -> ExitCode {
    orbist_trace::skip!("Developer rendering command without a session");
    let captured = || -> anyhow::Result<()> {
        orbist_desktop::snapshot::capture(
            state,
            std::path::Path::new(output),
            width.parse()?,
            height.parse()?,
        )
    };
    match captured() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            orbist_trace::err!("{state}: {error:#}");
            ExitCode::FAILURE
        }
    }
}
