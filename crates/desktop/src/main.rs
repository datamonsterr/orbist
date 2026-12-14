use std::process::ExitCode;
use std::rc::Rc;

use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use gpui_component::{Root, TitleBar};
use orbist_desktop::assets::{Assets, load_fonts};
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::os_motion::reduced_motion;
use orbist_desktop::ui::{self, Motion, Shell};

fn run_window() {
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
            app_id: Some("orbist".to_owned()),
            ..Default::default()
        };
        let opened = cx.open_window(options, |window, cx| {
            let shell = cx.new(|cx| {
                Shell::new(
                    Rc::new(FixtureWorkspace::sample()),
                    Motion::Live,
                    window,
                    cx,
                )
            });
            shell.update(cx, |shell, cx| shell.sync_focus(window, cx));
            cx.new(|cx| Root::new(shell, window, cx))
        });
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

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => {
            run_window();
            ExitCode::SUCCESS
        }
        #[cfg(feature = "snapshot")]
        ["--snapshot", state, output, width, height] => snapshot(state, output, width, height),
        _ => {
            eprintln!("Usage: orbist [--snapshot <state> <output.png> <width> <height>]");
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
