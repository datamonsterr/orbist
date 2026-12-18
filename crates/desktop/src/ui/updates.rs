use std::{rc::Rc, time::Duration};

use gpui::{AnyElement, AppContext, Context, IntoElement, ParentElement, Role, Styled, div, px};
use orbist_engine::execution::{ReleaseChannel, Upgrade};

use super::{
    Shell, boards,
    common::{control, icon, size_of},
};
use crate::{
    live::Home,
    pages::Intent::Update,
    theme,
    updates::{self, Action, Banner, Failure, Preferences},
};

#[derive(Default)]
pub(super) struct Updates {
    home: Option<Rc<Home>>,
    prefs: Preferences,
    banner: Option<Banner>,
    history: Option<Upgrade>,
    busy: bool,
    installing: bool,
    offer: Option<updates::Offer>,
    status: Option<String>,
}

fn failure_status(failure: Failure) -> String {
    orbist_trace::skip!("Only localized outcome categories are displayed");
    let version = env!("CARGO_PKG_VERSION");
    match failure {
        Failure::Verification => tr!(
            "Update verification failed. Running Orbist v{version}.",
            version = version
        ),
        Failure::Restart => tr!(
            "Restart failed. Running Orbist v{version}.",
            version = version
        ),
        Failure::RolledBack => tr!(
            "Update failed its health check. Rolled back to Orbist v{version}.",
            version = version
        ),
        Failure::Recovery => tr!(
            "Update interrupted. Reinstall Orbist before restarting. Running v{version}.",
            version = version
        ),
        Failure::Install => tr!(
            "Installation failed. Running Orbist v{version}.",
            version = version
        ),
    }
}

fn summary(upgrade: &Upgrade) -> String {
    orbist_trace::skip!("Formats version and release channel for the notice and history");
    let channel = match upgrade.channel {
        ReleaseChannel::Stable => tr!("Stable"),
        ReleaseChannel::Nightly => tr!("Nightly"),
    };
    tr!(
        "Orbist v{version} · {channel} · {count} changes",
        version = upgrade.version.trim_start_matches('v'),
        channel = channel,
        count = upgrade.changes
    )
}

impl Updates {
    fn fail(&mut self, failure: Failure) {
        orbist_trace::event!("desktop.update_failed");
        self.status = Some(failure_status(failure));
        self.banner = Some(Banner::Failed(failure));
        self.offer = None;
    }

    fn open_notes(&self, action: Action, cx: &Context<Shell>) {
        orbist_trace::skip!("Release URLs and documentation paths are never logged");
        let url = match (action, &self.banner, &self.history) {
            (Action::Notes, Some(Banner::Available(upgrade, _)), _) => {
                let version = upgrade.version.trim_start_matches('v');
                Some(format!(
                    "https://github.com/orbister/orbist/releases/tag/v{version}"
                ))
            }
            (Action::Notes, Some(Banner::Changed(upgrade)), _)
            | (Action::History, _, Some(upgrade)) => Some(upgrade.notes_url.clone()),
            (Action::Docs(i, j), _, Some(upgrade)) => upgrade
                .highlights
                .get(i)
                .and_then(|change| change.docs_pages.get(j))
                .map(|page| upgrade.docs_url(page)),
            _ => None,
        };
        if let Some(url) = url.filter(|url| url.starts_with("https://")) {
            super::open_url(url, cx);
        }
    }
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
                    let state = &mut shell.updates;
                    match changed {
                        Ok((Some(Banner::Failed(failure)), history)) => {
                            state.history = history;
                            state.fail(failure);
                        }
                        Ok((banner, history)) => {
                            state.history = history;
                            state.banner = banner;
                        }
                        Err(_) => state.fail(Failure::Recovery),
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
        if !matches!(state.banner, Some(Banner::Failed(_))) {
            state.status = Some(tr!("Checking for updates…").to_owned());
        }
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
                if matches!(state.banner, Some(Banner::Failed(_))) {
                    return;
                }
                match result {
                    Err(error)
                        if updates::verification_failed(&error)
                            && !matches!(state.banner, Some(Banner::Changed(_))) =>
                    {
                        state.fail(Failure::Verification);
                    }
                    Err(_) => {
                        state.status =
                            Some(tr!("Could not check for updates. Try again later.").to_owned());
                    }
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
                match result {
                    Ok(Banner::Failed(failure)) => state.fail(failure),
                    Ok(banner) => {
                        state.banner = Some(banner);
                        state.status = Some(tr!("Restart to finish updating").to_owned());
                    }
                    Err(_) => state.fail(Failure::Install),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn update_action(&mut self, action: Action, cx: &mut Context<Self>) {
        orbist_trace::skip!("run_setting records user actions before dispatch");
        let state = &mut self.updates;
        if state.installing && !matches!(action, Action::Notes | Action::History | Action::Docs(..))
        {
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
            Action::Check => {
                if matches!(state.banner, Some(Banner::Failed(_))) && !state.busy {
                    state.banner = None;
                }
                return self.check_release(cx);
            }
            Action::Install => return self.install_release(cx),
            Action::Restart => {
                if let Some(Banner::Installed(program)) = &state.banner {
                    cx.set_restart_path(program.clone());
                    cx.restart();
                }
                return;
            }
            Action::Notes | Action::History | Action::Docs(..) => {
                return state.open_notes(action, cx);
            }
            Action::Later => match state.banner.take() {
                Some(Banner::Available(upgrade, _)) if !state.busy => {
                    state.offer = None;
                    state.prefs.dismissed = Some(upgrade.version);
                    state.status = None;
                }
                Some(Banner::Changed(upgrade)) => {
                    if updates::dismiss_notice().is_err() {
                        state.banner = Some(Banner::Changed(upgrade));
                        self.notice = Some(tr!("Could not save dismissal. Try again.").to_owned());
                    }
                }
                Some(Banner::Failed(_)) => {}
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
        let mut rows = vec![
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
        ];
        if let Some(upgrade) = &self.updates.history {
            let history = tr!("Update history");
            rows.push(
                boards::row(format!("{history} · {}", summary(upgrade)))
                    .child(boards::titled(history, summary(upgrade)))
                    .child(boards::outline(
                        tr!("Open last release notes"),
                        tr!("Release notes"),
                        Update(Action::History),
                        cx,
                    ))
                    .into_any_element(),
            );
            for (i, change) in upgrade.highlights.iter().enumerate() {
                let mut row = boards::row(format!("{} · {}", change.title, change.body))
                    .child(boards::titled(change.title.clone(), change.body.clone()));
                for (j, page) in change.docs_pages.iter().enumerate() {
                    let label = tr!("Read {page}", page = page);
                    row = row.child(boards::link(
                        label.clone(),
                        label,
                        Update(Action::Docs(i, j)),
                        cx,
                    ));
                }
                rows.push(row.into_any_element());
            }
        }
        boards::section(tr!("Updates"), boards::divided(rows))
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
            Banner::Changed(upgrade) => (
                format!("{} · {}", tr!("What’s changed"), summary(upgrade)),
                Some(upgrade),
            ),
            Banner::Failed(failure) => (failure_status(*failure), None),
            Banner::Installed(_) => (tr!("Restart to finish updating").to_owned(), None),
        };
        let highlights = upgrade.map_or_default(|release| {
            release
                .highlights
                .iter()
                .take(3)
                .map(|change| change.title.as_str())
                .collect::<Vec<_>>()
                .join(" · ")
        });
        let mut row = control(
            "update-banner",
            Role::Status,
            format!("{title} {highlights}").trim_end().to_owned(),
        )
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
        if !highlights.is_empty() {
            text = text.child(div().text_color(theme::muted()).child(highlights));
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
            Banner::Failed(_) => row = row.child(add(tr!("Dismiss"), Action::Later)),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fixture::FixtureWorkspace,
        pages::SettingsTab,
        ui::{self, Motion},
    };

    #[gpui::test]
    fn update_controls_announce_results_and_keep_notes_reachable(cx: &mut gpui::TestAppContext) {
        orbist_trace::skip!("Renders accessible update names with a frozen fixture");
        cx.update(ui::init);
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(
                Rc::new(FixtureWorkspace::sample()),
                Motion::Frozen(0.),
                window,
                cx,
            )
        });
        cx.simulate_resize(gpui::size(px(1440.), px(3000.)));
        let upgrade = Upgrade {
            version: "0.2.0".into(),
            channel: ReleaseChannel::Stable,
            highlights: vec![orbist_engine::execution::Change {
                id: "history".into(),
                title: tr!("Update history").into(),
                body: tr!("Read earlier notes").into(),
                docs_pages: vec!["docs/updates".into()],
            }],
            changes: 2,
            notes_url: "https://example.invalid/docs/whats-new/".into(),
        };
        cx.update(|window, cx| {
            window.activate_window();
            shell.update(cx, |shell, cx| {
                shell.show_settings(SettingsTab::General, window, cx);
                shell.updates.history = Some(upgrade.clone());
                shell.updates.banner = Some(Banner::Changed(upgrade));
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let channel = tr!("Release channel");
        for label in [
            tr!("Release notes").to_owned(),
            tr!("Dismiss").to_owned(),
            format!("{channel}: {}", tr!("Stable")),
            format!("{channel}: {}", tr!("Nightly")),
            format!("{}, {}", tr!("Install updates automatically"), tr!("off")),
            tr!("Check for updates").to_owned(),
            tr!("Open last release notes").to_owned(),
            tr!("Read {page}", page = "docs/updates"),
        ] {
            assert!(
                cx.debug_bounds(crate::locale::intern(&label)).is_some(),
                "{label}"
            );
        }
        for failure in [Failure::Verification, Failure::Restart, Failure::RolledBack] {
            cx.update(|window, cx| {
                shell.update(cx, |shell, cx| {
                    shell.updates.fail(failure);
                    cx.notify();
                });
                window.draw(cx).clear(cx);
            });
            let label = failure_status(failure);
            assert!(label.contains(env!("CARGO_PKG_VERSION")));
            assert!(
                cx.debug_bounds(crate::locale::intern(&label)).is_some(),
                "{label}"
            );
        }
    }
}
