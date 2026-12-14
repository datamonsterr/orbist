use std::borrow::Cow;

use gpui::{App, AssetSource, SharedString};

macro_rules! embedded {
    ($($path:literal),* $(,)?) => {
        const FILES: &[(&str, &[u8])] = &[
            $(($path, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/", $path))),)*
        ];
    };
}

embedded![
    "marks/claude.svg",
    "marks/codex.svg",
    "marks/antigravity.svg",
    "marks/cursor.svg",
    "marks/grok.svg",
    "marks/pi.svg",
    "marks/claude-broken.svg",
    "marks/codex-broken.svg",
    "marks/antigravity-broken.svg",
    "marks/cursor-broken.svg",
    "marks/grok-broken.svg",
    "marks/pi-broken.svg",
    "icons/activity.svg",
    "icons/alert.svg",
    "icons/appearance.svg",
    "icons/automation.svg",
    "icons/bell.svg",
    "icons/board.svg",
    "icons/brand.svg",
    "icons/branch.svg",
    "icons/building.svg",
    "icons/check.svg",
    "icons/chevron.svg",
    "icons/clock.svg",
    "icons/close.svg",
    "icons/crew.svg",
    "icons/devices.svg",
    "icons/doc.svg",
    "icons/folder.svg",
    "icons/general.svg",
    "icons/globe.svg",
    "icons/heart.svg",
    "icons/hook.svg",
    "icons/integrations.svg",
    "icons/intelligence.svg",
    "icons/keyboard.svg",
    "icons/knowledge.svg",
    "icons/laptop.svg",
    "icons/mic.svg",
    "icons/monitor.svg",
    "icons/network.svg",
    "icons/panels.svg",
    "icons/pin.svg",
    "icons/plus.svg",
    "icons/power.svg",
    "icons/projects.svg",
    "icons/pulse.svg",
    "icons/runbooks.svg",
    "icons/search.svg",
    "icons/send.svg",
    "icons/secrets.svg",
    "icons/server.svg",
    "icons/sliders.svg",
    "icons/tag.svg",
    "icons/terminal.svg",
    "icons/trash.svg",
    "icons/usage.svg",
    "icons/zap.svg",
];

const FONTS: [&[u8]; 5] = [
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/fonts/SpaceGrotesk-Light.ttf"
    )),
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/fonts/SpaceGrotesk-Regular.ttf"
    )),
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/fonts/SpaceGrotesk-Medium.ttf"
    )),
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/fonts/JetBrainsMono-Regular.ttf"
    )),
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/fonts/JetBrainsMono-Medium.ttf"
    )),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(FILES
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(FILES
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::new_static(name))
            .collect())
    }
}

pub fn load_fonts(cx: &App) -> anyhow::Result<()> {
    cx.text_system()
        .add_fonts(FONTS.iter().map(|font| Cow::Borrowed(*font)).collect())
}
