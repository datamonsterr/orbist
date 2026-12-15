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
use orbist_desktop::tray::TrayAction;
use orbist_desktop::ui::{self, Motion, Shell};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

struct Tray {
    _icon: TrayIcon,
}

impl Global for Tray {}

fn menu() -> anyhow::Result<Menu> {
    let menu = Menu::new();
    for action in TrayAction::ALL {
        menu.append(&MenuItem::with_id(action.id(), action.label(), true, None))?;
    }
    Ok(menu)
}

fn chosen() -> Option<TrayAction> {
    let event = MenuEvent::receiver().try_recv().ok()?;
    TrayAction::from_id(&event.id.0)
}

fn tray() -> anyhow::Result<TrayIcon> {
    let template = brand::tray_icon(32, [233, 238, 248]).context("cannot draw the icon")?;
    let (width, height) = template.dimensions();
    let icon = Icon::from_rgba(template.into_raw(), width, height)?;
    let builder = TrayIconBuilder::new()
        .with_tooltip("Orbist")
        .with_menu(Box::new(menu()?));
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(icon);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.with_icon(icon);
    Ok(builder.build()?)
}

const USAGE: &str = "Usage: orbist [--debug] [--headless [ARGS...]] | --version | --snapshot <state> <output.png> <width> <height> | --help";

fn run_window(home: Rc<Home>) {
    gpui_platform::application().with_assets(Assets).run(|cx| {
        if let Err(error) = load_fonts(cx) {
            orbist_trace::event!("desktop.fonts_failed", "error": format!("{error:#}"));
            eprintln!("Cannot load the embedded fonts: {error}");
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
        let opened = cx.open_window(options, |window, cx| {
            let shell = cx
                .new(|cx| Shell::new(Rc::new(LiveWorkspace::new(home)), Motion::Live, window, cx));
            shell.update(cx, |shell, cx| {
                shell.sync_focus(window, cx);
                shell.watch_tray(chosen, window, cx);
                shell.watch_runs(window, cx);
                let (post, clicked) = announce::notifier();
                shell.watch_notices(post, clicked, window, cx);
            });
            cx.new(|cx| Root::new(shell, window, cx))
        });
        match tray() {
            Ok(tray) => {
                orbist_trace::event!("desktop.tray_ready");
                cx.set_global(Tray { _icon: tray });
            }
            Err(error) => {
                orbist_trace::event!("desktop.tray_failed", "error": format!("{error:#}"));
                eprintln!("Cannot show the tray icon: {error:#}");
            }
        }
        cx.spawn(async move |cx| match opened.await {
            Ok(_) => orbist_trace::event!("desktop.window_opened"),
            Err(error) => {
                orbist_trace::event!("desktop.window_failed", "error": error.to_string());
                eprintln!("Cannot open the window: {error}");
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
    if !rest.iter().any(|argument| argument == "--state")
        && let Ok(folder) = live::data_dir()
        && std::os::unix::net::UnixStream::connect(folder.join("local.sock")).is_ok()
    {
        rest.extend(["--state".into(), folder.into()]);
    }
}

fn headless(args: &[OsString]) -> Option<ExitCode> {
    let mut debug = false;
    let mut headless = false;
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        if arg == "--debug" && !debug {
            debug = true;
            index += 1;
        } else if arg == "--headless" && !headless {
            headless = true;
            index += 1;
        } else {
            break;
        }
    }
    if !headless {
        return None;
    }
    let mut rest: Vec<OsString> = args[index..].to_vec();
    if rest.is_empty() {
        rest.push("coordinator".into());
    }
    if rest[0] == "request-desktop" || rest[0] == "allow-desktop" || rest[0] == "forget-desktop" {
        target_running_window(&mut rest);
    }
    let mut forwarded = Vec::with_capacity(rest.len() + 1 + usize::from(debug));
    forwarded.push("orbist --headless".into());
    if debug {
        forwarded.push("--debug".into());
    }
    forwarded.extend(rest);
    Some(orbist_headless::start(&["--headless"], forwarded))
}

fn main() -> ExitCode {
    let raw: Vec<OsString> = std::env::args_os().collect();
    if let Some(code) = orbist_headless::dispatch(&raw, live::data_dir().ok()) {
        return code;
    }
    if let Some(ran) = headless(raw.get(1..).unwrap_or_default()) {
        return ran;
    }
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--version"] => {
            println!("orbist {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["--help"] | ["-h"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        [] | ["--debug"] => {
            let debug = arguments.len() == 1;
            let _trace = if debug {
                match orbist_trace::start("desktop") {
                    Ok(guard) => Some(guard),
                    Err(error) => {
                        eprintln!("Cannot start debug trace: {error}");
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
                    eprintln!("Cannot open the Orbist home: {error:#}");
                    ExitCode::FAILURE
                }
            }
        }
        #[cfg(feature = "snapshot")]
        ["--snapshot", state, output, width, height] => snapshot(state, output, width, height),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(feature = "snapshot")]
fn snapshot(state: &str, output: &str, width: &str, height: &str) -> ExitCode {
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
            eprintln!("{state}: {error:#}");
            ExitCode::FAILURE
        }
    }
}
