use std::collections::{BTreeMap, BTreeSet};

use orbist_policy::Permission;
use serde::{Deserialize, Serialize};

use super::{HoldReason, StepScope, TargetOs};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerSource {
    Template,
    Machine,
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub version: String,
    pub scope: StepScope,
    pub platform_names: BTreeMap<TargetOs, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerSpec {
    pub settings: BTreeMap<String, String>,
    pub tools: BTreeMap<String, ToolSpec>,
    pub permissions: BTreeMap<String, Permission>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindingPolicy {
    pub denied_settings: BTreeSet<String>,
    pub denied_tools: BTreeSet<String>,
    pub allow_system_installs: bool,
    pub permission_ceilings: BTreeMap<String, Permission>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformSubstitution {
    pub logical: String,
    pub native: String,
    pub os: TargetOs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverriddenLayer {
    pub source: LayerSource,
    pub value: String,
    pub rejected_by_policy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedSetting {
    pub key: String,
    pub value: Option<String>,
    pub winner: Option<LayerSource>,
    pub overrides: Vec<OverriddenLayer>,
    pub held: Option<HoldReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedTool {
    pub logical_name: String,
    pub native_name: Option<String>,
    pub version: String,
    pub scope: StepScope,
    pub winner: LayerSource,
    pub overrides: Vec<OverriddenLayer>,
    pub substitution: Option<PlatformSubstitution>,
    pub held: Option<HoldReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedPermission {
    pub capability: String,
    pub effective: Permission,
    pub winner: LayerSource,
    pub policy_clamped: bool,
    pub rejected_layers: Vec<LayerSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedPlan {
    pub os: TargetOs,
    pub settings: BTreeMap<String, ResolvedSetting>,
    pub tools: BTreeMap<String, ResolvedTool>,
    pub permissions: BTreeMap<String, ResolvedPermission>,
    pub held_steps: Vec<(String, HoldReason)>,
}

#[must_use]
pub fn resolve_template(
    os: TargetOs,
    template: &LayerSpec,
    machine: &LayerSpec,
    project: &LayerSpec,
    policy: &BindingPolicy,
) -> ResolvedPlan {
    let layers = [
        (LayerSource::Template, template),
        (LayerSource::Machine, machine),
        (LayerSource::Project, project),
    ];

    let mut held_steps = Vec::new();
    let settings = resolve_settings(&layers, policy, &mut held_steps);
    let tools = resolve_tools(os, &layers, policy, &mut held_steps);
    let permissions = resolve_permissions(&layers, policy);

    ResolvedPlan {
        os,
        settings,
        tools,
        permissions,
        held_steps,
    }
}

/// Resolve only the scalar settings shared by the device API and desktop.
#[must_use]
pub fn device_layers(
    config: &orbist_protocol::control::DeviceSettings,
) -> BTreeMap<String, ResolvedSetting> {
    use orbist_protocol::control::SettingKey;
    orbist_trace::skip!("Pure machine and template layer resolution");
    let mut template = LayerSpec::default();
    for key in [
        SettingKey::Routing,
        SettingKey::Integrations,
        SettingKey::VaultReference,
        SettingKey::Panels,
        SettingKey::Observe,
        SettingKey::ProjectIsolation,
        SettingKey::Preset,
        SettingKey::Cap,
    ] {
        template
            .settings
            .insert(format!("{key:?}"), format!("{:?}", key.choices()[0]));
    }
    let mut machine = LayerSpec::default();
    for (key, value) in &config.values {
        machine
            .settings
            .insert(format!("{key:?}"), format!("{value:?}"));
    }
    resolve_settings(
        &[
            (LayerSource::Template, &template),
            (LayerSource::Machine, &machine),
            (LayerSource::Project, &LayerSpec::default()),
        ],
        &BindingPolicy::default(),
        &mut Vec::new(),
    )
}

fn resolve_settings(
    layers: &[(LayerSource, &LayerSpec); 3],
    policy: &BindingPolicy,
    held_steps: &mut Vec<(String, HoldReason)>,
) -> BTreeMap<String, ResolvedSetting> {
    let mut keys = BTreeSet::new();
    for (_, layer) in layers {
        keys.extend(layer.settings.keys().cloned());
    }

    let mut out = BTreeMap::new();
    for key in keys {
        let mut winner: Option<(LayerSource, String)> = None;
        let mut overrides = Vec::new();
        let mut held = None;

        if policy.denied_settings.contains(&key) {
            for (source, layer) in layers {
                if let Some(value) = layer.settings.get(&key) {
                    overrides.push(OverriddenLayer {
                        source: *source,
                        value: value.clone(),
                        rejected_by_policy: true,
                    });
                }
            }
            let reason = HoldReason::PolicyRestricted {
                detail: format!("setting {key} is restricted by binding policy"),
            };
            held_steps.push((key.clone(), reason.clone()));
            held = Some(reason);
        } else {
            for (source, layer) in layers {
                if let Some(value) = layer.settings.get(&key)
                    && let Some((prev_source, prev_value)) =
                        winner.replace((*source, value.clone()))
                {
                    overrides.push(OverriddenLayer {
                        source: prev_source,
                        value: prev_value,
                        rejected_by_policy: false,
                    });
                }
            }
        }

        let (win_source, win_value) = match winner {
            Some((source, value)) => (Some(source), Some(value)),
            None => (None, None),
        };
        out.insert(
            key.clone(),
            ResolvedSetting {
                key,
                value: win_value,
                winner: win_source,
                overrides,
                held,
            },
        );
    }
    out
}

fn resolve_tools(
    os: TargetOs,
    layers: &[(LayerSource, &LayerSpec); 3],
    policy: &BindingPolicy,
    held_steps: &mut Vec<(String, HoldReason)>,
) -> BTreeMap<String, ResolvedTool> {
    let mut names = BTreeSet::new();
    for (_, layer) in layers {
        names.extend(layer.tools.keys().cloned());
    }

    let mut out = BTreeMap::new();
    for logical_name in names {
        let mut winner: Option<(LayerSource, &ToolSpec)> = None;
        let mut overrides = Vec::new();

        for (source, layer) in layers {
            if let Some(spec) = layer.tools.get(&logical_name)
                && let Some((prev_source, prev_spec)) = winner.replace((*source, spec))
            {
                overrides.push(OverriddenLayer {
                    source: prev_source,
                    value: prev_spec.version.clone(),
                    rejected_by_policy: false,
                });
            }
        }

        let Some((win_source, spec)) = winner else {
            continue;
        };

        let mut held = None;
        let mut native_name = None;
        let mut substitution = None;

        if policy.denied_tools.contains(&logical_name) {
            let reason = HoldReason::PolicyRestricted {
                detail: format!("tool {logical_name} is denied by binding policy"),
            };
            held_steps.push((logical_name.clone(), reason.clone()));
            held = Some(reason);
        } else if spec.scope == StepScope::SystemPrivilege && !policy.allow_system_installs {
            let reason = HoldReason::PolicyRestricted {
                detail: format!("system install for {logical_name} is restricted by policy"),
            };
            held_steps.push((logical_name.clone(), reason.clone()));
            held = Some(reason);
        } else if let Some(native) = spec.platform_names.get(&os) {
            native_name = Some(native.clone());
            substitution = Some(PlatformSubstitution {
                logical: logical_name.clone(),
                native: native.clone(),
                os,
            });
        } else {
            let reason = HoldReason::UnsupportedPlatform {
                os,
                target: logical_name.clone(),
            };
            held_steps.push((logical_name.clone(), reason.clone()));
            held = Some(reason);
        }

        out.insert(
            logical_name.clone(),
            ResolvedTool {
                logical_name,
                native_name,
                version: spec.version.clone(),
                scope: spec.scope,
                winner: win_source,
                overrides,
                substitution,
                held,
            },
        );
    }
    out
}

fn resolve_permissions(
    layers: &[(LayerSource, &LayerSpec); 3],
    policy: &BindingPolicy,
) -> BTreeMap<String, ResolvedPermission> {
    let mut capabilities = BTreeSet::new();
    for (_, layer) in layers {
        capabilities.extend(layer.permissions.keys().cloned());
    }
    capabilities.extend(policy.permission_ceilings.keys().cloned());

    let mut out = BTreeMap::new();
    for capability in capabilities {
        let ceiling = policy
            .permission_ceilings
            .get(&capability)
            .copied()
            .unwrap_or(Permission::Allow);

        let mut chosen_source = LayerSource::Template;
        let mut chosen_permission = ceiling;
        let mut policy_clamped = false;
        let mut rejected_layers = Vec::new();

        for (source, layer) in layers {
            if let Some(&requested) = layer.permissions.get(&capability) {
                if requested < ceiling {
                    policy_clamped = true;
                    rejected_layers.push(*source);
                } else {
                    chosen_source = *source;
                    chosen_permission = requested;
                }
            }
        }

        let effective = chosen_permission.max(ceiling);
        out.insert(
            capability.clone(),
            ResolvedPermission {
                capability,
                effective,
                winner: chosen_source,
                policy_clamped,
                rejected_layers,
            },
        );
    }
    out
}

#[must_use]
pub fn to_effective_settings(
    plan: &ResolvedPlan,
    target: &str,
    desired_revision: &str,
    applied_revision: &str,
) -> Vec<orbist_protocol::fleet::EffectiveSettingView> {
    orbist_trace::skip!(
        "Projects 3-layer onboarding template resolution into the shared effective setting view"
    );
    let source_name = |source: Option<LayerSource>| match source {
        Some(LayerSource::Template) => "template",
        Some(LayerSource::Machine) => "device",
        Some(LayerSource::Project) => "project",
        None => "policy",
    };
    let pending = !applied_revision.is_empty() && applied_revision != desired_revision;
    let mut out = Vec::new();
    for setting in plan.settings.values() {
        out.push(orbist_protocol::fleet::EffectiveSettingView {
            key: format!("settings.{}", setting.key),
            value: setting.value.clone().unwrap_or_else(|| "denied".to_owned()),
            source: source_name(setting.winner).to_owned(),
            target: target.to_owned(),
            policy_limit: setting.held.as_ref().map(|reason| format!("{reason:?}")),
            desired_revision: desired_revision.to_owned(),
            applied_revision: applied_revision.to_owned(),
            pending,
            conflict: None,
        });
    }
    for tool in plan.tools.values() {
        out.push(orbist_protocol::fleet::EffectiveSettingView {
            key: format!("tools.{}", tool.logical_name),
            value: tool.version.clone(),
            source: source_name(Some(tool.winner)).to_owned(),
            target: target.to_owned(),
            policy_limit: tool.held.as_ref().map(|reason| format!("{reason:?}")),
            desired_revision: desired_revision.to_owned(),
            applied_revision: applied_revision.to_owned(),
            pending,
            conflict: None,
        });
    }
    for permission in plan.permissions.values() {
        out.push(orbist_protocol::fleet::EffectiveSettingView {
            key: format!("permission.{}", permission.capability),
            value: format!("{:?}", permission.effective),
            source: source_name(Some(permission.winner)).to_owned(),
            target: target.to_owned(),
            policy_limit: permission
                .policy_clamped
                .then(|| "Clamped by binding policy ceiling".to_owned()),
            desired_revision: desired_revision.to_owned(),
            applied_revision: applied_revision.to_owned(),
            pending,
            conflict: None,
        });
    }
    out
}
