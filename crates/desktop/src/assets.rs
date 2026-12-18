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
    "icons/actual.svg",
    "icons/atlassian.svg",
    "icons/back.svg",
    "icons/bars.svg",
    "icons/batch.svg",
    "icons/bitbucket.svg",
    "icons/bolt.svg",
    "icons/book.svg",
    "icons/calendar.svg",
    "icons/cards.svg",
    "icons/chat.svg",
    "icons/check-circle.svg",
    "icons/code.svg",
    "icons/coin.svg",
    "icons/cols.svg",
    "icons/copy.svg",
    "icons/cpu.svg",
    "icons/dots.svg",
    "icons/down.svg",
    "icons/download.svg",
    "icons/drop.svg",
    "icons/eye.svg",
    "icons/flask.svg",
    "icons/gauge.svg",
    "icons/gemini.svg",
    "icons/gitlab.svg",
    "icons/google.svg",
    "icons/grid.svg",
    "icons/group.svg",
    "icons/hash.svg",
    "icons/image.svg",
    "icons/hexagon.svg",
    "icons/inbox.svg",
    "icons/layers.svg",
    "icons/level-high.svg",
    "icons/level-low.svg",
    "icons/level-medium.svg",
    "icons/linear.svg",
    "icons/link.svg",
    "icons/lock.svg",
    "icons/max.svg",
    "icons/merge.svg",
    "icons/move.svg",
    "icons/pr.svg",
    "icons/msg.svg",
    "icons/music.svg",
    "icons/next.svg",
    "icons/notion.svg",
    "icons/once.svg",
    "icons/pause.svg",
    "icons/pencil.svg",
    "icons/phone.svg",
    "icons/pick.svg",
    "icons/pointer.svg",
    "icons/prev.svg",
    "icons/refresh.svg",
    "icons/repo.svg",
    "icons/reset.svg",
    "icons/route.svg",
    "icons/scale.svg",
    "icons/scope.svg",
    "icons/shield.svg",
    "icons/size.svg",
    "icons/spark.svg",
    "icons/star.svg",
    "icons/stop.svg",
    "icons/type.svg",
    "icons/user.svg",
    "icons/vol.svg",
    "icons/wrench.svg",
    "icons/x.svg",
    "icons/zoom.svg",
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
    "icons/claude.svg",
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
    "icons/choice-laptop.svg",
    "icons/enter.svg",
    "icons/chevron-down.svg",
    "icons/chevron-left.svg",
    "icons/arrow-up-right.svg",
    "icons/list.svg",
    "icons/crew-prev.svg",
    "icons/crew-next.svg",
    "icons/choice-remote.svg",
    "icons/choice-pulse.svg",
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

#[must_use]
pub fn has(path: &str) -> bool {
    orbist_trace::skip!("Asset lookup reads only embedded bytes");
    FILES.iter().any(|(name, _)| *name == path)
}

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
