use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context as _, bail};
use gpui::{AppContext, HeadlessAppContext, px, size};
use gpui_component::Root;

use crate::assets::{Assets, load_fonts};
use crate::fixture::FixtureWorkspace;
use crate::session::Overlay;
use crate::ui::{self, Motion, Shell};

struct State {
    workspace: FixtureWorkspace,
    motion: Motion,
    reduce_motion: bool,
    overlay: Option<Overlay>,
}

fn state(name: &str) -> anyhow::Result<State> {
    let main = |overlay| State {
        workspace: FixtureWorkspace::every_state(),
        motion: Motion::Frozen(0.35),
        reduce_motion: false,
        overlay,
    };
    Ok(match name {
        "main-rest" => main(None),
        "main-reduced-motion" => State {
            motion: Motion::Live,
            reduce_motion: true,
            ..main(None)
        },
        "stack-open" => main(Some(Overlay::Cards)),
        "search-open" => main(Some(Overlay::Search)),
        "first-run" => State {
            workspace: FixtureWorkspace::first_run(),
            ..main(None)
        },
        "settings-general" => main(Some(Overlay::Settings)),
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
        });
        cx.new(|cx| Root::new(view, window, cx))
    })?;
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))?;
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
