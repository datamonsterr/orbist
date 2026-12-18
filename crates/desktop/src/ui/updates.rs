use std::{rc::Rc, time::Duration};

use gpui::{AnyElement, AppContext, Context, IntoElement, ParentElement, Role, Styled, div, px};
use orbist_engine::execution::ReleaseChannel;

use super::{
    Shell, boards,
    common::{control, icon, size_of},
};
use crate::{
    live::Home,
    pages::Intent::Update,
    theme,
    updates::{self, Action, Banner, Preferences},
};

#[derive(Default)]
pub(super) struct Updates {
    home: Option<Rc<Home>>,
    prefs: Preferences,
    banner: Option<Banner>,
    busy: bool,
    installing: bool,
    offer: Option<updates::Offer>,
    status: Option<String>,
}

fn failure_status(error: &anyhow::Error) -> String {
    orbist_trace::skip!("Formats update errors for display under Settings -> General -> Updates");
    tr!("Update failed: {reason}", reason = format!("{error:#}"))
}

impl Shell {
    pub fn watch_updates(&mut self, home: Rc<Home>, cx: &mut Context<Self>) {
        orbist_trace::event!("desktop.updates_started");
        self.updates.prefs = home.update_preferences();
        self.updates.home = Some(home);
        self.updates.busy = true;
        let notice = cx.background_spawn(async { updates::changed() });
        cx.spawn(async move |shell, cx| {
            let changed = notice.await;
            if shell
                .update(cx, |shell, cx| {
                    shell.updates.busy = false;
                    shell.updates.banner = changed.unwrap_or_default();
                    if let (Some(home), Some(Banner::Changed(upgrade))) =
                        (&shell.updates.home, &shell.updates.banner)
                    {
                        home.show_upgrade(Some(upgrade));
                    }
                    shell.check_release(cx);
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            loop {
                cx.background_executor()
                    .timer(Duration::from_hours(6))
                    .await;
                if shell.update(cx, Self::check_release).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn check_release(&mut self, cx: &mut Context<Self>) {
        orbist_trace::skip!("The background operation records the channel and result");
        let state = &mut self.updates;
        if state.busy || state.home.is_none() || matches!(state.banner, Some(Banner::Installed(_)))
        {
            return;
        }
        let prefs = state.prefs.clone();
        let channel = prefs.channel;
        state.busy = true;
        state.status = Some(tr!("Checking for updates…").to_owned());
        cx.notify();
        let task = cx.background_spawn(async move { updates::check(&prefs) });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _updated = shell.update(cx, |shell, cx| {
                orbist_trace::event!("desktop.update_finished", "success": result.is_ok());
                let state = &mut shell.updates;
                state.busy = false;
                if state.prefs.channel != channel {
                    return shell.check_release(cx);
                }
                match result {
                    Err(error) => state.status = Some(failure_status(&error)),
                    Ok(result) => {
                        state.status = Some(
                            if result.is_some() {
                                tr!("Update available")
                            } else {
                                tr!("No new updates")
                            }
                            .to_owned(),
                        );
                        let (banner, offer) = result.unzip();
                        state.offer = offer;
                        if !matches!(state.banner, Some(Banner::Changed(_))) {
                            state.banner = banner;
                            if state.prefs.automatic {
                                shell.install_release(cx);
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_release(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.updates;
        if state.busy || !matches!(state.banner, Some(Banner::Available(_, true))) {
            return;
        }
        let Some(offer) = state.offer.take() else {
            return self.check_release(cx);
        };
        let channel = state.prefs.channel;
        orbist_trace::event!("desktop.install_started", "automatic": state.prefs.automatic);
        state.busy = true;
        state.installing = true;
        state.status = Some(tr!("Installing update…").to_owned());
        cx.notify();
        let task = cx.background_spawn(async move { updates::install(offer, channel) });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _updated = shell.update(cx, |shell, cx| {
                let state = &mut shell.updates;
                state.busy = false;
                state.installing = false;
                state.status = Some(match result {
                    Ok(banner) => {
                        state.banner = Some(banner);
                        tr!("Restart to finish updating").to_owned()
                    }
                    Err(error) => {
                        let status = failure_status(&error);
                        shell.notice = Some(status.clone());
                        orbist_trace::event!("desktop.install_failed");
                        status
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn update_action(&mut self, action: Action, cx: &mut Context<Self>) {
        orbist_trace::skip!("run_setting records user actions before dispatch");
        let state = &mut self.updates;
        if state.installing && !matches!(action, Action::Notes | Action::Later) {
            return;
        }
        match action {
            Action::Channel(channel) => {
                state.prefs.channel = channel;
                if matches!(state.banner, Some(Banner::Available(..))) {
                    state.banner = None;
                }
            }
            Action::Automatic => state.prefs.automatic = !state.prefs.automatic,
            Action::Check => return self.check_release(cx),
            Action::Install => return self.install_release(cx),
            Action::Restart => {
                if let Some(Banner::Installed(program)) = &state.banner {
                    cx.set_restart_path(program.clone());
                    cx.restart();
                }
                return;
            }
            Action::Notes => {
                if let Some(Banner::Available(upgrade, _) | Banner::Changed(upgrade)) =
                    &state.banner
                {
                    let version = upgrade.version.trim_start_matches('v');
                    super::open_url(
                        format!("https://github.com/orbister/orbist/releases/tag/v{version}"),
                        cx,
                    );
                }
                return;
            }
            Action::Later => match state.banner.take() {
                Some(Banner::Available(upgrade, _)) if !state.busy => {
                    state.offer = None;
                    state.prefs.dismissed = Some(upgrade.version);
                    state.status = None;
                }
                Some(Banner::Changed(_)) => {
                    if let Some(home) = &state.home {
                        home.show_upgrade(None);
                    }
                    orbist_trace::event!("desktop.upgrade_notice_dismissed");
                }
                other => state.banner = other,
            },
        }
        if let Some(home) = &state.home {
            home.save_updates(state.prefs.clone());
        }
        if matches!(action, Action::Channel(_) | Action::Automatic)
            || (action == Action::Later && state.offer.is_some())
        {
            self.check_release(cx);
        }
        cx.notify();
    }

    pub(super) fn update_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        orbist_trace::skip!("Settings controls reflect the saved release preferences");
        let prefs = &self.updates.prefs;
        let channel = tr!("Release channel");
        let automatic = tr!("Install updates automatically");
        let check = tr!("Check for updates");
        let choices = vec![
            (
                tr!("Stable").to_owned(),
                Update(Action::Channel(ReleaseChannel::Stable)),
            ),
            (
                tr!("Nightly").to_owned(),
                Update(Action::Channel(ReleaseChannel::Nightly)),
            ),
        ];
        boards::section(
            tr!("Updates"),
            boards::divided([
                boards::row(channel)
                    .child(icon("tag", 16., theme::quiet()))
                    .child(boards::titled(channel, ""))
                    .child(boards::segmented(
                        channel,
                        choices,
                        usize::from(prefs.channel == ReleaseChannel::Nightly),
                        cx,
                    ))
                    .into_any_element(),
                boards::row(automatic)
                    .child(icon("download", 16., theme::quiet()))
                    .child(boards::titled(automatic, ""))
                    .child(boards::switch(
                        automatic,
                        prefs.automatic,
                        Update(Action::Automatic),
                        cx,
                    ))
                    .into_any_element(),
                boards::row(check)
                    .child(icon("refresh", 16., theme::quiet()))
                    .child(boards::titled(
                        tr!("Orbist v{version}", version = env!("CARGO_PKG_VERSION")),
                        self.updates.status.clone().unwrap_or_default(),
                    ))
                    .child(boards::outline(check, check, Update(Action::Check), cx))
                    .into_any_element(),
            ]),
        )
    }

    pub(super) fn update_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        orbist_trace::skip!("Renders a non-modal release notice without changing its status");
        let banner = self.updates.banner.as_ref()?;
        let (title, upgrade) = match banner {
            Banner::Available(upgrade, _) => (
                tr!(
                    "Orbist v{version} available",
                    version = upgrade.version.trim_start_matches('v')
                ),
                Some(upgrade),
            ),
            Banner::Changed(upgrade) => (tr!("What’s changed").to_owned(), Some(upgrade)),
            Banner::Installed(_) => (tr!("Restart to finish updating").to_owned(), None),
        };
        let mut row = control("update-banner", Role::Status, title.clone())
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .px(px(16.))
            .py(px(10.))
            .bg(theme::surface())
            .border_b_1()
            .border_color(theme::hairline())
            .text_size(size_of(13.));
        let mut text = div()
            .flex_1()
            .min_w_0()
            .child(div().text_color(theme::accent()).child(title));
        if let Some(upgrade) = upgrade {
            let highlights = upgrade
                .highlights
                .iter()
                .take(3)
                .map(|change| change.title.as_str())
                .collect::<Vec<_>>()
                .join(" · ");
            if !highlights.is_empty() {
                text = text.child(
                    div()
                        .truncate()
                        .text_color(theme::muted())
                        .child(highlights),
                );
            }
        }
        row = row.child(text);
        let mut add =
            |label: &'static str, action| boards::outline(label, label, Update(action), cx);
        match banner {
            Banner::Available(_, allowed) => {
                row = row.child(add(
                    if *allowed {
                        tr!("What’s new")
                    } else {
                        tr!("Open release page")
                    },
                    Action::Notes,
                ));
                if self.updates.busy {
                    row = row.child(self.updates.status.clone().unwrap_or_default());
                } else {
                    if *allowed {
                        row = row.child(add(tr!("Update now"), Action::Install));
                    }
                    row = row.child(add(tr!("Later"), Action::Later));
                }
            }
            Banner::Installed(_) => row = row.child(add(tr!("Restart Orbist"), Action::Restart)),
            Banner::Changed(_) => {
                row = row
                    .child(add(tr!("Release notes"), Action::Notes))
                    .child(add(tr!("Dismiss"), Action::Later));
            }
        }
        Some(row.into_any_element())
    }
}

#[cfg(feature = "snapshot")]
impl Shell {
    pub(crate) fn preview_update(&mut self) {
        use orbist_engine::execution::{Change, Upgrade};
        orbist_trace::skip!("Static update notice for the visual reference");
        self.updates.banner = Some(Banner::Available(
            Upgrade {
                version: "0.2.0".into(),
                channel: ReleaseChannel::Stable,
                highlights: vec![Change {
                    id: "updates".into(),
                    title: tr!("Check for updates in Settings").into(),
                    body: String::new(),
                    docs_pages: vec![],
                }],
                changes: 1,
                notes_url: String::new(),
            },
            true,
        ));
    }
}
