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

fn run_window(home: Rc<Home>) {
    gpui_platform::application().with_assets(Assets).run(|cx| {
        if let Err(error) = load_fonts(cx) {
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
            Ok(tray) => cx.set_global(Tray { _icon: tray }),
            Err(error) => eprintln!("Cannot show the tray icon: {error:#}"),
        }
        cx.spawn(async move |cx| {
            if let Err(error) = opened.await {
                eprintln!("Cannot open the window: {error}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}

fn target_running_window(rest: &mut Vec<std::ffi::OsString>) {
    if !rest.iter().any(|argument| argument == "--state")
        && let Ok(folder) = live::data_dir()
        && std::os::unix::net::UnixStream::connect(folder.join("local.sock")).is_ok()
    {
        rest.extend(["--state".into(), folder.into()]);
    }
}

fn headless() -> Option<ExitCode> {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next()? != "--headless" {
        return None;
    }
    let mut rest: Vec<_> = arguments.collect();
    if rest.is_empty() {
        rest.push("coordinator".into());
    }
    if rest[0] == "request-desktop" || rest[0] == "allow-desktop" || rest[0] == "forget-desktop" {
        target_running_window(&mut rest);
    }
    let program = std::iter::once("orbist --headless".into());
    Some(orbist_headless::start(&["--headless"], program.chain(rest)))
}

fn main() -> ExitCode {
    if let Some(code) = orbist_headless::dispatch(
        &std::env::args_os().collect::<Vec<_>>(),
        live::data_dir().ok(),
    ) {
        return code;
    }
    if let Some(ran) = headless() {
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
        [] => match live::data_dir().and_then(|folder| Home::open(&folder)) {
            Ok(home) => {
                run_window(home);
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("Cannot open the Orbist home: {error:#}");
                ExitCode::FAILURE
            }
        },
        #[cfg(feature = "snapshot")]
        ["--snapshot", state, output, width, height] => snapshot(state, output, width, height),
        _ => {
            eprintln!(
                "Usage: orbist [--version | --snapshot <state> <output.png> <width> <height>]"
            );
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
