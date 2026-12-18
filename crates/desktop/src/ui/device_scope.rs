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
        SettingsTab::Intelligence => tr!("Intelligence"),
        SettingsTab::Projects => tr!("Projects"),
        SettingsTab::Panels => tr!("Panels"),
        SettingsTab::Secrets => tr!("Secrets"),
        SettingsTab::Observe => tr!("Observe"),
        SettingsTab::Integrations => tr!("Integrations"),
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
                .map_or_else(|| tr!("This computer").into(), |(_, name)| name),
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
            self.scope.error = Some(tr!("unsupported").into());
            self.scope.config = None;
            return;
        };
        self.scope.busy = true;
        let task = cx.background_spawn(async move {
            match reply.recv_timeout(Duration::from_secs(10)) {
                Ok(Ok(LocalReply::Output(view))) => {
                    serde_json::from_value::<DeviceSettings>(view["revision"].clone())
                        .map(|config| (config, view))
                        .map_err(|_| tr!("unsupported").to_owned())
                }
                Ok(Err(reason)) => Err(reason),
                _ => Err(tr!("Device unavailable").into()),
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
        if self.scope.busy {
            return;
        }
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
    let name = selected.map_or(tr!("unavailable"), |d| d.name.as_str());
    let online = selected.is_some_and(|d| d.online);
    let rev = shell.scope.config.as_ref().map_or_else(String::new, |c| {
        tr!(
            "rev {applied}/{desired}",
            applied = c.applied,
            desired = c.desired
        )
    });
    let state = if online { "" } else { tr!("Offline") };
    Some(
        button("device-scope", tr!("Device"))
            .p(px(4.))
            .child(dot(
                if online {
                    theme::accent()
                } else {
                    theme::muted()
                },
                7.,
            ))
            .child(tr!(
                "Device  {name}  {state}  {rev} ▾",
                name = name,
                state = state,
                rev = rev
            ))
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
                    tr!("{name} · Offline", name = d.name)
                };
                button(
                    ("choose-device", index),
                    tr!("Device: {label}", label = label),
                )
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
            body.child(tr!("Device unavailable · no longer available"))
                .child(
                    button("reset-device", tr!("Choose this computer"))
                        .child(tr!("Choose this computer"))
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
    let label = tr!("Editing {name}", name = name);
    body = body.child(control("editing-device", Role::Label, label.clone()).child(label));
    if let Some(message) = &shell.scope.error {
        let message = label_for(message);
        body = body.child(control("device-error", Role::Alert, message).child(message));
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
        body = body.child(tr!(
            "Offline · stale rev {revision} · last contact {seconds}s ago",
            revision = config.applied,
            seconds = seconds
        ));
    }
    if config.failed {
        body = body.child(tr!("Install failed · review settings"));
    } else if config.pending() {
        body = body.child(if device.online {
            tr!("Pending rev {revision}", revision = config.desired)
        } else {
            tr!(
                "Pending rev {revision} · applies when {name} reconnects",
                revision = config.desired,
                name = name
            )
        });
    }
    Some(rows(shell, device, config, body, cx).into_any_element())
}

fn rows(
    shell: &Shell,
    device: &Choice,
    config: &DeviceSettings,
    mut body: gpui::Div,
    cx: &mut Context<Shell>,
) -> gpui::Div {
    orbist_trace::skip!("Render only allowlisted fields on the selected page");
    let view = &shell.scope.view;
    let name = &device.name;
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
            tr!(" · limit 2")
        } else {
            ""
        };
        let label = tr!(
            "{key}: {value}",
            key = label_for(&format!("{key:?}")),
            value = label_for(&format!("{value:?}"))
        );
        body = body.child(
            button(("device-row", key as usize), label.clone())
                .p(px(6.))
                .child(tr!(
                    "{label} · {source}{limit}",
                    label = label,
                    source = label_for(source),
                    limit = limit
                ))
                .on_click(cx.listener(move |shell, _, _, cx| shell.toggle_device(key, cx))),
        );
    }
    if let Some(node) = device.node.clone() {
        if shell.pages.tab == SettingsTab::Secrets {
            body = body.child(tr!(
                "Vault references only · credentials stay on this device"
            ));
        }
        if shell.pages.tab == SettingsTab::Intelligence && device.online {
            let label = tr!("Sign in on {name}", name = name);
            body = body.child(
                button("device-login", label.clone())
                    .child(tr!("Codex · {label}", label = label))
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
                body = body.child(label_for(status));
            }
        }
    }
    body
}

fn label_for(value: &str) -> &'static str {
    orbist_trace::skip!("Only known device labels and safe errors are displayed");
    match value {
        "Routing" => tr!("Routing"),
        "Integrations" => tr!("Integrations"),
        "VaultReference" => tr!("VaultReference"),
        "Panels" => tr!("Panels"),
        "Observe" => tr!("Observe"),
        "ProjectIsolation" => tr!("ProjectIsolation"),
        "Preset" => tr!("Preset"),
        "Cap" => tr!("Cap"),
        "On" => tr!("On"),
        "Off" => tr!("Off"),
        "Balanced" => tr!("Balanced"),
        "Quiet" => tr!("Quiet"),
        "DeviceVault" => tr!("DeviceVault"),
        "AccountVault" => tr!("AccountVault"),
        "One" => tr!("One"),
        "Two" => tr!("Two"),
        "machine" => tr!("machine"),
        "project" => tr!("project"),
        "template" => tr!("template"),
        "Waiting" => tr!("Waiting"),
        "Offline" => tr!("Offline"),
        "Failed" => tr!("Failed"),
        "unsupported" => tr!("unsupported"),
        "Device unavailable" => tr!("Device unavailable"),
        "Device unavailable · no longer available" => {
            tr!("Device unavailable · no longer available")
        }
        "Complete the device prompt on that computer" => {
            tr!("Complete the device prompt on that computer")
        }
        "Signed in" => tr!("Signed in"),
        "Device busy" => tr!("Device busy"),
        "Edited elsewhere — review" => tr!("Edited elsewhere — review"),
        _ => tr!("Device unavailable"),
    }
}
