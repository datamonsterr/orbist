use super::{
    Shell,
    common::{button, control, dot},
};
use crate::{pages::SettingsTab, theme};
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled, div,
    px,
};
use orbist_protocol::{
    LocalReply, LocalRequest, NodeKey,
    control::{DeviceSettings, SettingKey},
};
use serde_json::Value;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Scope {
    node: Option<NodeKey>,
    menu: bool,
    generation: u64,
    busy: bool,
    checked: Option<Instant>,
    config: Option<DeviceSettings>,
    view: Value,
    error: Option<String>,
}

pub(super) fn title(tab: SettingsTab) -> &'static str {
    orbist_trace::skip!("Static page scope classification");
    match tab.group() {
        SettingsTab::Intelligence => "Intelligence",
        SettingsTab::Projects => "Projects",
        SettingsTab::Panels => "Panels",
        SettingsTab::Secrets => "Secrets",
        SettingsTab::Observe => "Observe",
        SettingsTab::Integrations => "Integrations",
        _ => "",
    }
}

struct Choice {
    node: Option<NodeKey>,
    name: String,
    online: bool,
}

impl Shell {
    pub(super) fn remote_scope(&self) -> bool {
        orbist_trace::skip!("Guard against displaying local forms under a remote name");
        self.scope.node.is_some() && !title(self.pages.tab).is_empty()
    }

    fn choices(&self) -> Vec<Choice> {
        orbist_trace::skip!("Snapshot enrolled computers by stable identity");
        let fleet = self.sources().fleet();
        let mut choices = vec![Choice {
            node: None,
            name: fleet
                .home_device
                .map_or_else(|| "This computer".into(), |(_, name)| name),
            online: true,
        }];
        choices.extend(
            fleet
                .devices
                .into_iter()
                .filter(|d| d.role.runs_work())
                .map(|d| Choice {
                    node: Some(d.node),
                    name: d.name,
                    online: d.online,
                }),
        );
        choices
    }

    pub(super) fn refresh_device(&mut self, cx: &mut Context<Self>) {
        orbist_trace::skip!("Throttle read-only status refreshes while Settings is open");
        if title(self.pages.tab).is_empty()
            || self.scope.busy
            || self
                .scope
                .checked
                .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
            || (self.scope.node.is_none() && self.choices().len() < 2)
        {
            return;
        }
        self.read_device(cx);
    }

    fn read_device(&mut self, cx: &mut Context<Self>) {
        orbist_trace::skip!("Read selected device without changing selection");
        self.device_call(
            LocalRequest::DeviceConfig {
                device: self.scope.node.clone(),
            },
            cx,
        );
    }

    fn device_call(&mut self, request: LocalRequest, cx: &mut Context<Self>) {
        let write = !matches!(request, LocalRequest::DeviceConfig { .. });
        orbist_trace::event!("desktop.device_settings","write":write);
        self.scope.checked = Some(Instant::now());
        self.scope.generation += 1;
        let generation = self.scope.generation;
        let Some(reply) = self.sources().device_request(request) else {
            self.scope.error = Some("unsupported".into());
            self.scope.config = None;
            return;
        };
        self.scope.busy = true;
        let task = cx.background_spawn(async move {
            match reply.recv_timeout(Duration::from_secs(10)) {
                Ok(Ok(LocalReply::Output(view))) => {
                    serde_json::from_value::<DeviceSettings>(view["revision"].clone())
                        .map(|config| (config, view))
                        .map_err(|_| "unsupported".to_owned())
                }
                Ok(Err(reason)) => Err(reason),
                _ => Err("Device unavailable".into()),
            }
        });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _updated = shell.update(cx, |shell, cx| {
                if shell.scope.generation != generation {
                    return;
                }
                shell.scope.busy = false;
                match result {
                    Ok((config, view)) => {
                        shell.scope.config = Some(config);
                        shell.scope.view = view;
                    }
                    Err(reason) => {
                        shell.scope.config = None;
                        shell.scope.error = Some(reason);
                        if write {
                            shell.read_device(cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle_device(&mut self, key: SettingKey, cx: &mut Context<Self>) {
        orbist_trace::skip!("device_call traces the submitted edit");
        let Some(config) = self.scope.config.as_mut() else {
            return;
        };
        let [first, second] = key.choices();
        let value = if config.values.get(&key) == Some(&second) {
            first
        } else {
            second
        };
        let base_revision = config.desired;
        config.desired += 1;
        config.values.insert(key, value);
        self.scope.error = None;
        self.device_call(
            LocalRequest::SetDeviceSetting {
                device: self.scope.node.clone(),
                key,
                value,
                base_revision,
            },
            cx,
        );
    }
}

pub(super) fn picker(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    orbist_trace::skip!("Render device status in the Settings title bar");
    if title(shell.pages.tab).is_empty() {
        return None;
    }
    let choices = shell.choices();
    if choices.len() < 2 {
        return None;
    }
    let selected = choices.iter().find(|d| d.node == shell.scope.node);
    let name = selected.map_or("unavailable", |d| d.name.as_str());
    let online = selected.is_some_and(|d| d.online);
    let rev = shell
        .scope
        .config
        .as_ref()
        .map_or_else(String::new, |c| format!("rev {}/{}", c.applied, c.desired));
    let state = if online { "" } else { "Offline" };
    Some(
        button("device-scope", "Device")
            .p(px(4.))
            .child(dot(
                if online {
                    theme::accent()
                } else {
                    theme::muted()
                },
                7.,
            ))
            .child(format!("Device  {name}  {state}  {rev} ▾"))
            .on_click(cx.listener(|shell, _, _, cx| {
                shell.scope.menu = !shell.scope.menu;
                cx.notify();
            }))
            .into_any_element(),
    )
}

pub(super) fn menu(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    orbist_trace::skip!("Render choices only for scoped pages");
    if !shell.scope.menu || title(shell.pages.tab).is_empty() || shell.choices().len() < 2 {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_col()
            .items_end()
            .px(px(16.))
            .children(shell.choices().into_iter().enumerate().map(|(index, d)| {
                let label = if d.online {
                    d.name
                } else {
                    format!("{} · Offline", d.name)
                };
                button(("choose-device", index), format!("Device: {label}"))
                    .p(px(6.))
                    .child(label)
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.scope = Scope {
                            node: d.node.clone(),
                            generation: shell.scope.generation,
                            ..Scope::default()
                        };
                        shell.read_device(cx);
                    }))
            }))
            .into_any_element(),
    )
}

#[allow(clippy::too_many_lines)]
pub(super) fn banner(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    orbist_trace::skip!("Display resolved rows without exposing local editors on another computer");
    if title(shell.pages.tab).is_empty() {
        return None;
    }
    let choices = shell.choices();
    if choices.len() < 2 && shell.scope.node.is_none() {
        return None;
    }
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(8.))
        .bg(theme::hover());
    let Some(device) = choices.iter().find(|d| d.node == shell.scope.node) else {
        return Some(
            body.child("Device unavailable · no longer available")
                .child(
                    button("reset-device", "Choose this computer")
                        .child("Choose this computer")
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.scope = Scope {
                                generation: shell.scope.generation + 1,
                                ..Scope::default()
                            };
                            shell.read_device(cx);
                        })),
                )
                .into_any_element(),
        );
    };
    let name = &device.name;
    let label = format!("Editing {name}");
    body = body.child(control("editing-device", Role::Label, label.clone()).child(label));
    if let Some(message) = &shell.scope.error {
        body = body
            .child(control("device-error", Role::Alert, message.clone()).child(message.clone()));
    }
    let Some(config) = &shell.scope.config else {
        return Some(body.into_any_element());
    };
    let view = &shell.scope.view;
    if !device.online {
        let last = view["last_contact_ms"].as_u64().unwrap_or_default();
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .saturating_sub(last / 1000);
        body = body.child(format!(
            "Offline · stale rev {} · last contact {seconds}s ago",
            config.applied
        ));
    }
    if config.failed {
        body = body.child("Install failed · review settings");
    } else if config.pending() {
        body = body.child(if device.online {
            format!("Pending rev {}", config.desired)
        } else {
            format!(
                "Pending rev {} · applies when {name} reconnects",
                config.desired
            )
        });
    }
    let keys: &[SettingKey] = match shell.pages.tab.group() {
        SettingsTab::Intelligence => &[SettingKey::Routing, SettingKey::Preset, SettingKey::Cap],
        SettingsTab::Projects => &[SettingKey::ProjectIsolation],
        SettingsTab::Panels => &[SettingKey::Panels],
        SettingsTab::Secrets => &[SettingKey::VaultReference],
        SettingsTab::Observe => &[SettingKey::Observe],
        SettingsTab::Integrations => &[SettingKey::Integrations],
        _ => &[],
    };
    for &key in keys {
        let value = config.values.get(&key).copied().unwrap_or(key.choices()[0]);
        let row = &view["settings"][format!("{key:?}")];
        let source = row["winner"].as_str().unwrap_or("machine");
        let limit = if key == SettingKey::Cap {
            " · limit 2"
        } else {
            ""
        };
        let label = format!("{key:?}: {value:?}");
        body = body.child(
            button(("device-row", key as usize), label.clone())
                .p(px(6.))
                .child(format!("{label} · {source}{limit}"))
                .on_click(cx.listener(move |shell, _, _, cx| shell.toggle_device(key, cx))),
        );
    }
    if let Some(node) = device.node.clone() {
        if shell.pages.tab == SettingsTab::Secrets {
            body = body.child("Vault references only · credentials stay on this device");
        }
        if shell.pages.tab == SettingsTab::Intelligence && device.online {
            let label = format!("Sign in on {name}");
            body = body.child(
                button("device-login", label.clone())
                    .child(format!("Codex · {label}"))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.device_call(
                            LocalRequest::DeviceSignIn {
                                device: node.clone(),
                            },
                            cx,
                        )
                    })),
            );
            if let Some(status) = view["sign_in"].as_str() {
                body = body.child(status.to_owned());
            }
        }
    }
    Some(body.into_any_element())
}
