use super::{
    Shell,
    common::{button, control, dot},
};
use crate::{pages::SettingsTab, theme};
use gpui::{
    AnyElement, AppContext, Context, IntoElement, ParentElement, Role, StatefulInteractiveElement,
    Styled, div, px,
};
use orbist_protocol::{
    LocalReply, LocalRequest, NodeKey,
    control::{DeviceSettings, SettingKey, SettingValue},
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

pub(super) fn title(shell: &Shell) -> &'static str {
    orbist_trace::skip!("Static page scope classification");
    match shell.pages.tab {
        SettingsTab::Intelligence => tr!("Intelligence"),
        SettingsTab::Projects => tr!("Projects"),
        SettingsTab::Integrations => tr!("Integrations"),
        SettingsTab::Observe if crate::pages::observe_shown(shell.sources()) => tr!("Observe"),
        SettingsTab::Secrets => tr!("Secrets"),
        SettingsTab::Panels
        | SettingsTab::Appearance
        | SettingsTab::Keyboard
        | SettingsTab::General
        | SettingsTab::Devices
        | SettingsTab::DeviceHealth(_)
        | SettingsTab::PersonalCloud
        | SettingsTab::MachineSetup(_)
        | SettingsTab::ProjectPage(_)
        | SettingsTab::Models
        | SettingsTab::Routing
        | SettingsTab::Limits
        | SettingsTab::Usage
        | SettingsTab::Runbooks
        | SettingsTab::Automation
        | SettingsTab::AutomationRule(_)
        | SettingsTab::Observe => "",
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
        self.scope.node.is_some() && !title(self).is_empty()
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
        if title(self).is_empty()
            || self.scope.busy
            || self
                .scope
                .checked
                .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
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
        if self.scope.busy {
            return;
        }
        let Some(config) = self.scope.config.as_mut() else {
            return;
        };
        let references = &self.scope.view["references"];
        let row = &self.scope.view["settings"][format!("{key:?}")];
        let Some(current) = row["desired"].as_str().or_else(|| row["value"].as_str()) else {
            return;
        };
        let Some(value) = next_value(key, current, references) else {
            return;
        };
        let base_revision = config.desired;
        config.desired += 1;
        self.scope.view["settings"][format!("{key:?}")]["desired"] =
            Value::String(format!("{value:?}"));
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

fn next_value(key: SettingKey, current: &str, references: &Value) -> Option<SettingValue> {
    orbist_trace::skip!("Cycle only through available choices on the selected device");
    let choices = key.choices();
    let start = choices
        .iter()
        .position(|v| format!("{v:?}") == current || (*v == SettingValue::Two && current == "2"))
        .map_or(1, |index| index + 1);
    choices
        .iter()
        .copied()
        .cycle()
        .skip(start)
        .take(choices.len())
        .find(|v| {
            key != SettingKey::Reference
                || (*v == SettingValue::Automatic || references[format!("{v:?}")] == true)
                    && format!("{v:?}") != current
        })
}

pub(super) fn picker(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    orbist_trace::skip!("Render device status in the Settings title bar");
    if title(shell).is_empty() {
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
    if !shell.scope.menu || title(shell).is_empty() || shell.choices().len() < 2 {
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
    if title(shell).is_empty() {
        return None;
    }
    let choices = shell.choices();
    if choices.len() < 2 && shell.scope.node.is_none() && shell.scope.config.is_none() {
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
    body = health(body, shell.pages.tab, &shell.scope.view, device, config);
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
    Some(rows(shell, device, body, cx).into_any_element())
}

fn health(
    mut body: gpui::Div,
    tab: SettingsTab,
    view: &Value,
    device: &Choice,
    config: &DeviceSettings,
) -> gpui::Div {
    orbist_trace::skip!("Display health only for the selected computer");
    let contact = view["last_contact_ms"].as_u64().map(|last| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .saturating_sub(last / 1000)
    });
    if tab == SettingsTab::Observe {
        let state = if device.online {
            tr!("Online")
        } else {
            tr!("Offline")
        };
        let revision = tr!(
            "rev {applied}/{desired}",
            applied = config.applied,
            desired = config.desired
        );
        let status = format!("{state} · {revision}");
        body = body.child(control("device-status", Role::Label, status.clone()).child(status));
        if let Some(free) = view["free_mib"].as_u64() {
            body = body.child(tr!("{free} MiB free", free = free));
        }
        if device.online {
            body = body.child(contact.map_or_else(
                || format!("{} · {}", tr!("Last contact"), tr!("unknown")),
                |seconds| tr!("Last contact · {seconds}s ago", seconds = seconds),
            ));
        }
    }
    if !device.online {
        body = body.child(contact.map_or_else(
            || tr!("Offline · stale rev {revision}", revision = config.applied),
            |seconds| {
                tr!(
                    "Offline · stale rev {revision} · last contact {seconds}s ago",
                    revision = config.applied,
                    seconds = seconds
                )
            },
        ));
    }
    body
}

fn rows(shell: &Shell, device: &Choice, mut body: gpui::Div, cx: &mut Context<Shell>) -> gpui::Div {
    orbist_trace::skip!("Render only allowlisted fields on the selected page");
    let view = &shell.scope.view;
    let name = &device.name;
    let keys: &[SettingKey] = match shell.pages.tab {
        SettingsTab::Intelligence if device.node.is_some() => {
            &[SettingKey::Preset, SettingKey::Cap, SettingKey::Routing]
        }
        SettingsTab::Intelligence => &[SettingKey::Preset, SettingKey::Cap],
        SettingsTab::Projects => &[SettingKey::Permission],
        SettingsTab::Integrations => &[SettingKey::Mcp],
        SettingsTab::Observe => &[SettingKey::Diagnostics],
        SettingsTab::Secrets => &[SettingKey::Reference],
        _ => &[],
    };
    for &key in keys {
        let row = &view["settings"][format!("{key:?}")];
        let (Some(value), Some(source)) = (row["value"].as_str(), row["winner"].as_str()) else {
            body = body.child(tr!("unsupported"));
            continue;
        };
        let limit = row["policy_limit"]
            .as_str()
            .map_or_else(String::new, |limit| tr!(" · limit {limit}", limit = limit));
        let desired = row["desired"].as_str().map_or_else(String::new, |desired| {
            tr!(
                " · desired {desired}",
                desired = setting_label(key, desired)
            )
        });
        let label = tr!(
            "{key}: {value}",
            key = key_label(key),
            value = if key == SettingKey::Cap {
                value
            } else {
                setting_label(key, value)
            }
        );
        let detail = tr!(
            "{label} · {source}{limit}{desired}",
            label = label,
            source = label_for(source),
            limit = limit,
            desired = desired
        );
        let id = ("device-row", key as usize);
        let current = row["desired"].as_str().unwrap_or(value);
        if next_value(key, current, &view["references"]).is_none() {
            body = body.child(control(id, Role::Label, label).child(detail));
        } else {
            body = body.child(
                button(id, label)
                    .p(px(6.))
                    .child(detail)
                    .on_click(cx.listener(move |shell, _, _, cx| shell.toggle_device(key, cx))),
            );
        }
    }
    if shell.pages.tab == SettingsTab::Secrets {
        return reference_list(body, view);
    }
    if shell.pages.tab == SettingsTab::Intelligence
        && let Some(node) = device.node.clone().filter(|_| device.online)
    {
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
                    );
                })),
        );
        if let Some(status) = view["sign_in"].as_str() {
            body = body.child(label_for(status));
        }
    }
    body
}

fn reference_list(mut body: gpui::Div, view: &Value) -> gpui::Div {
    orbist_trace::skip!("Show public reference names and presence flags only");
    for value in SettingKey::Reference.choices() {
        if *value == SettingValue::Automatic {
            continue;
        }
        let key = format!("{value:?}");
        if let Some(available) = view["references"][key.as_str()].as_bool() {
            let label = tr!(
                "{key}: {value}",
                key = setting_label(SettingKey::Reference, &key),
                value = if available {
                    tr!("Available")
                } else {
                    tr!("Missing")
                }
            );
            body = body.child(
                control(
                    ("device-reference", *value as usize),
                    Role::Label,
                    label.clone(),
                )
                .child(label),
            );
        }
    }
    body
}

fn key_label(key: SettingKey) -> &'static str {
    orbist_trace::skip!("Translate machine controls");
    match key {
        SettingKey::Routing => tr!("Routing"),
        SettingKey::Permission => tr!("Tool permission"),
        SettingKey::Mcp => tr!("MCP"),
        SettingKey::Diagnostics => tr!("Health readings in trace"),
        SettingKey::Reference => tr!("Credential reference"),
        SettingKey::Preset => tr!("Preset"),
        SettingKey::Cap => tr!("Cap"),
    }
}

fn setting_label(key: SettingKey, value: &str) -> &'static str {
    orbist_trace::skip!("Only known machine values and preset overrides are displayed");
    let Some(choice) = key.choices().iter().find(|v| format!("{v:?}") == value) else {
        return label_for(value);
    };
    match choice {
        SettingValue::Automatic => tr!("Automatic"),
        SettingValue::ExplicitOnly => tr!("Explicit only"),
        SettingValue::Inherit => tr!("Inherit"),
        SettingValue::Ask => tr!("Ask before tools"),
        SettingValue::Configured => tr!("Configured servers"),
        SettingValue::Disabled => tr!("Disabled"),
        SettingValue::Normal => tr!("Normal"),
        SettingValue::Quiet => tr!("Quiet"),
        SettingValue::SystemCodex => tr!("Codex"),
        SettingValue::SystemClaude => tr!("Claude"),
        SettingValue::SystemAgy => tr!("Antigravity"),
        SettingValue::Kimi => tr!("Kimi Code"),
        SettingValue::OpenRouter => tr!("OpenRouter"),
        SettingValue::Grok => tr!("Grok"),
        SettingValue::Balanced => tr!("Balanced"),
        SettingValue::Background => tr!("Background"),
        SettingValue::One => tr!("One"),
        SettingValue::Two => tr!("Two"),
    }
}

fn label_for(value: &str) -> &'static str {
    orbist_trace::skip!("Only known device labels and safe errors are displayed");
    match value {
        "Machine policy" => tr!("Machine policy"),
        "Worker capacity" => tr!("Worker capacity"),
        "Load recommendation" => tr!("Load recommendation"),
        "Default" => tr!("Default"),
        "Device" => tr!("Device"),
        "Participation" => tr!("Participation"),
        "Dedicated" => tr!("Dedicated"),
        "Paused" => tr!("Paused"),
        "Waiting" => tr!("Waiting"),
        "Offline" => tr!("Offline"),
        "Failed" => tr!("Failed"),
        "unsupported" => tr!("unsupported"),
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

#[cfg(test)]
mod tests {
    use super::{SettingKey, SettingValue, Value, next_value};

    #[test]
    fn references_skip_absent_or_missing_credentials_and_wrap_to_automatic() {
        orbist_trace::skip!("Exercise presence flags without accessing credentials");
        let references = serde_json::json!({
            format!("{:?}", SettingValue::SystemCodex): false,
            format!("{:?}", SettingValue::SystemClaude): true,
        });
        let next = |value| next_value(SettingKey::Reference, &format!("{value:?}"), &references);
        assert_eq!(
            next(SettingValue::Automatic),
            Some(SettingValue::SystemClaude)
        );
        assert_eq!(
            next(SettingValue::SystemClaude),
            Some(SettingValue::Automatic)
        );
        assert_eq!(
            next_value(SettingKey::Reference, "Automatic", &Value::Null),
            None
        );
    }
}
