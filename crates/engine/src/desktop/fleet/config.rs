use std::collections::BTreeMap;

use orbist_fleet::{Coordinator, Liveness, ReplicaError};
use orbist_protocol::{
    NodeKey,
    cloud::Profile,
    fleet::{EffectiveSettingView, MachineConfigurationView, SettingConflictView},
};
use serde::{Deserialize, Serialize};

use crate::{journal, work};

pub const SETTING_KEYS: [&str; 9] = [
    "Harness",
    "Account",
    "Credential",
    "Environment",
    "MCP",
    "Skill",
    "Version",
    "Permission",
    "Routing",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingRecord {
    pub value: String,
    #[serde(default)]
    pub applied_value: Option<String>,
    pub source: String,
    pub target: String,
    pub desired_rev: u64,
    pub applied_rev: u64,
    #[serde(default)]
    pub policy_limit: Option<String>,
    #[serde(default)]
    pub conflict: Option<SettingConflictView>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MachineConfigRecord {
    #[serde(default)]
    pub desired_rev: u64,
    #[serde(default)]
    pub applied_rev: u64,
    #[serde(default)]
    pub last_verified_ms: Option<u64>,
    #[serde(default)]
    pub standalone_homes: bool,
    #[serde(default)]
    pub overrides: BTreeMap<String, SettingRecord>,
}

fn config_key(node: &NodeKey) -> String {
    orbist_trace::skip!("Pure journal key formatter for machine configuration");
    format!("desktop/machine_config/{}", node.0)
}

fn profile_key(node: &NodeKey) -> String {
    orbist_trace::skip!("Pure journal key formatter for machine access profile");
    format!("desktop/member_profile/{}", node.0)
}

fn task_needs_key(task: &str) -> String {
    orbist_trace::skip!("Pure journal key formatter for task setting requirements");
    format!("desktop/task_needs/{task}")
}

pub fn set_member_profile(
    home: &mut Coordinator,
    node: &NodeKey,
    profile: Profile,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("fleet.profile_set", "node": node.0.clone());
    super::commit(home, journal::put(profile_key(node), &profile)?)
}

pub fn member_profile(home: &Coordinator, node: &NodeKey) -> Result<Profile, ReplicaError> {
    orbist_trace::skip!("Read-only lookup of a member's access profile");
    Ok(journal::get(home, &profile_key(node))?.unwrap_or(Profile::Worker))
}

pub fn set_task_needs(
    home: &mut Coordinator,
    task: &str,
    keys: &[String],
) -> Result<(), ReplicaError> {
    orbist_trace::event!("task.needs_set", "task": task, "count": keys.len());
    super::commit(home, journal::put(task_needs_key(task), &keys.to_vec())?)
}

fn task_needs(home: &Coordinator, task: &str) -> Result<Vec<String>, ReplicaError> {
    orbist_trace::skip!("Read-only lookup of task setting dependencies");
    Ok(journal::get(home, &task_needs_key(task))?.unwrap_or_default())
}

fn load_record(home: &Coordinator, node: &NodeKey) -> Result<MachineConfigRecord, ReplicaError> {
    orbist_trace::skip!("Read-only lookup of stored machine configuration");
    Ok(
        journal::get(home, &config_key(node))?.unwrap_or_else(|| MachineConfigRecord {
            desired_rev: 1,
            applied_rev: 1,
            last_verified_ms: None,
            standalone_homes: false,
            overrides: BTreeMap::new(),
        }),
    )
}

fn save_record(
    home: &mut Coordinator,
    node: &NodeKey,
    record: &MachineConfigRecord,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Persists updated machine configuration record");
    super::commit(home, journal::put(config_key(node), record)?)
}

fn enforce_policy_limit(
    key: &str,
    raw_value: &str,
    profile: Profile,
) -> Result<(String, Option<String>), String> {
    orbist_trace::skip!("Pure managed policy and harness limit check");
    let value = raw_value.trim();
    if value.is_empty() {
        return Err("Setting value cannot be empty.".to_owned());
    }
    if key.eq_ignore_ascii_case("Credential")
        && !value.starts_with("vault://")
        && !matches!(value, "system" | "keyring" | "default")
    {
        return Ok((
            "vault://restricted".to_owned(),
            Some("Credentials must use a vault reference or system login".to_owned()),
        ));
    }
    let lower = value.to_ascii_lowercase();
    if key.eq_ignore_ascii_case("Permission") {
        match profile {
            Profile::Restricted if lower != "deny" => {
                return Ok((
                    "Deny".to_owned(),
                    Some("Clamped to Deny by Restricted profile ceiling".to_owned()),
                ));
            }
            Profile::Worker
                if matches!(
                    lower.as_str(),
                    "allow" | "unrestricted" | "danger-full-access"
                ) =>
            {
                return Ok((
                    "Ask".to_owned(),
                    Some("Clamped to Ask by Worker managed policy limit".to_owned()),
                ));
            }
            _ => {}
        }
    }
    if (key.eq_ignore_ascii_case("Environment") || key.eq_ignore_ascii_case("Routing"))
        && lower.contains("danger-full-access")
    {
        return Ok((
            "workspace-write".to_owned(),
            Some("Clamped to workspace-write by harness sandbox limit".to_owned()),
        ));
    }
    Ok((value.to_owned(), None))
}

fn machine_label(home: &Coordinator, node: &NodeKey) -> String {
    orbist_trace::skip!("Pure lookup of machine display name");
    if *node == home.identity().node_key {
        let name = home.identity().device_name.as_str();
        if name.is_empty() || name == "embedded" {
            return "This computer".to_owned();
        }
        return name.to_owned();
    }
    home.member_name(node)
        .filter(|name| !name.is_empty())
        .unwrap_or(&node.0)
        .to_owned()
}

fn is_remote_offline(home: &Coordinator, node: &NodeKey) -> bool {
    orbist_trace::skip!("Read-only check of whether a remote member is offline");
    *node != home.identity().node_key
        && home
            .status(node, home.now())
            .is_none_or(|status| status.liveness != Liveness::Online)
}

pub fn record_worker_revision(
    home: &mut Coordinator,
    node: &NodeKey,
    applied_rev_hint: Option<&str>,
    verified_ms: Option<u64>,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("fleet.worker_revision_recorded", "node": node.0.clone());
    let mut record = load_record(home, node)?;
    let mut changed = false;
    if let Some(verified) = verified_ms
        && record.last_verified_ms.is_none_or(|prev| verified > prev)
    {
        record.last_verified_ms = Some(verified);
        changed = true;
    }
    if let Some(hint) = applied_rev_hint
        && let Ok(parsed) = hint.trim().parse::<u64>()
        && parsed > record.applied_rev
        && parsed <= record.desired_rev
    {
        record.applied_rev = parsed;
        changed = true;
    }
    let has_conflict = record
        .overrides
        .values()
        .any(|entry| entry.conflict.is_some());
    if !has_conflict && !is_remote_offline(home, node) {
        for entry in record.overrides.values_mut() {
            if entry.applied_rev < entry.desired_rev {
                entry.applied_rev = entry.desired_rev;
                entry.applied_value = Some(entry.value.clone());
                changed = true;
            }
        }
        if record.applied_rev < record.desired_rev {
            record.applied_rev = record.desired_rev;
            changed = true;
        }
    }
    if changed {
        save_record(home, node, &record)?;
    }
    Ok(())
}

pub fn edit_machine_setting(
    home: &mut Coordinator,
    target: &str,
    key: &str,
    raw_value: &str,
    now_ms: u64,
) -> Result<MachineConfigurationView, String> {
    let key = key.trim();
    if matches!(key, "Cap" | "Preset") {
        return Err("Use device settings for machine capacity".into());
    }
    if key.is_empty() {
        return Err("Setting key cannot be empty.".to_owned());
    }
    let node = super::resolve_member(home, target).unwrap_or_else(|| {
        if target == "This computer" || target == home.identity().device_name {
            home.identity().node_key.clone()
        } else {
            NodeKey(target.to_owned())
        }
    });
    let profile = member_profile(home, &node).map_err(super::text)?;
    let (value, policy_limit) = enforce_policy_limit(key, raw_value, profile)?;
    let mut record = load_record(home, &node).map_err(super::text)?;
    let machine = machine_label(home, &node);
    let remote = node != home.identity().node_key;
    let offline = is_remote_offline(home, &node);
    let next_rev = record.desired_rev.saturating_add(1).max(2);
    let source = if remote {
        format!("device.{machine}")
    } else {
        "device.local".to_owned()
    };

    apply_setting_edit(
        &mut record,
        key,
        value,
        policy_limit,
        source,
        machine,
        remote && offline,
        next_rev,
        now_ms,
    );
    orbist_trace::event!(
        "fleet.setting_edited",
        "node": node.0.clone(),
        "key": key,
        "offline": offline
    );
    save_record(home, &node, &record).map_err(super::text)?;
    machine_configuration(home, &node.0).map_err(super::text)
}

#[allow(clippy::too_many_arguments)]
fn apply_setting_edit(
    record: &mut MachineConfigRecord,
    key: &str,
    value: String,
    policy_limit: Option<String>,
    source: String,
    machine: String,
    deferred: bool,
    next_rev: u64,
    now_ms: u64,
) {
    orbist_trace::skip!("Updates a single machine setting record in memory before commit");
    if let Some(mut prev) = record.overrides.get(key).cloned() {
        if prev.desired_rev > prev.applied_rev && prev.value != value {
            prev.conflict = Some(SettingConflictView {
                ours: prev.value.clone(),
                theirs: value,
                reason: "Competing edit while prior revision is still pending".to_owned(),
            });
            prev.policy_limit = policy_limit.or(prev.policy_limit);
            record.overrides.insert(key.to_owned(), prev);
            return;
        }
        let applied_rev = if deferred { prev.applied_rev } else { next_rev };
        let applied_value = if deferred {
            prev.applied_value.or(Some(prev.value))
        } else {
            Some(value.clone())
        };
        record.desired_rev = next_rev;
        if !deferred {
            record.applied_rev = next_rev;
            record.last_verified_ms = Some(now_ms);
        }
        record.overrides.insert(
            key.to_owned(),
            SettingRecord {
                value,
                applied_value,
                source,
                target: machine,
                desired_rev: next_rev,
                applied_rev,
                policy_limit,
                conflict: None,
            },
        );
        return;
    }
    let base_rev = record.applied_rev.max(1);
    record.desired_rev = next_rev;
    let (applied_rev, applied_value) = if deferred {
        (base_rev, Some("default".to_owned()))
    } else {
        record.applied_rev = next_rev;
        record.last_verified_ms = Some(now_ms);
        (next_rev, Some(value.clone()))
    };
    record.overrides.insert(
        key.to_owned(),
        SettingRecord {
            value,
            applied_value,
            source,
            target: machine,
            desired_rev: next_rev,
            applied_rev,
            policy_limit,
            conflict: None,
        },
    );
}

pub fn resolve_setting_conflict(
    home: &mut Coordinator,
    target: &str,
    key: &str,
    keep_ours: bool,
    now_ms: u64,
) -> Result<MachineConfigurationView, String> {
    let node = super::resolve_member(home, target).unwrap_or_else(|| NodeKey(target.to_owned()));
    let mut record = load_record(home, &node).map_err(super::text)?;
    let Some(entry) = record.overrides.get_mut(key) else {
        return Err(format!("No pending conflict for {key}"));
    };
    let Some(conflict) = entry.conflict.take() else {
        return Err(format!("No conflict recorded for {key}"));
    };
    let chosen = if keep_ours {
        conflict.ours
    } else {
        conflict.theirs
    };
    record.desired_rev = record.desired_rev.saturating_add(1).max(2);
    entry.value.clone_from(&chosen);
    entry.desired_rev = record.desired_rev;
    if !is_remote_offline(home, &node) {
        entry.applied_rev = record.desired_rev;
        entry.applied_value = Some(chosen);
        let any_pending = record
            .overrides
            .values()
            .any(|item| item.applied_rev < item.desired_rev || item.conflict.is_some());
        if !any_pending {
            record.applied_rev = record.desired_rev;
            record.last_verified_ms = Some(now_ms);
        }
    }
    orbist_trace::event!(
        "fleet.setting_conflict_resolved",
        "node": node.0.clone(),
        "key": key,
        "keep_ours": keep_ours
    );
    save_record(home, &node, &record).map_err(super::text)?;
    machine_configuration(home, &node.0).map_err(super::text)
}

pub fn set_standalone_homes(
    home: &mut Coordinator,
    target: &str,
    enabled: bool,
) -> Result<MachineConfigurationView, String> {
    let node = super::resolve_member(home, target).unwrap_or_else(|| {
        if target == "This computer" || target == home.identity().device_name {
            home.identity().node_key.clone()
        } else {
            NodeKey(target.to_owned())
        }
    });
    let mut record = load_record(home, &node).map_err(super::text)?;
    record.standalone_homes = enabled;
    orbist_trace::event!(
        "fleet.standalone_homes_set",
        "node": node.0.clone(),
        "enabled": enabled
    );
    save_record(home, &node, &record).map_err(super::text)?;
    machine_configuration(home, &node.0).map_err(super::text)
}

fn push_override_view(
    key: &str,
    entry: &SettingRecord,
    show_transition: bool,
    settings: &mut Vec<EffectiveSettingView>,
    pending_settings: &mut Vec<String>,
    conflicts: &mut Vec<String>,
) {
    orbist_trace::skip!("Projects a stored setting override into a read-only view");
    let pending = entry.applied_rev < entry.desired_rev || entry.conflict.is_some();
    if pending {
        pending_settings.push(key.to_owned());
    }
    if let Some(conflict) = &entry.conflict {
        conflicts.push(format!(
            "{key}: {} vs {} ({})",
            conflict.ours, conflict.theirs, conflict.reason
        ));
    }
    let value = if show_transition && pending {
        entry.applied_value.as_deref().map_or_else(
            || entry.value.clone(),
            |applied| format!("{applied} -> {}", entry.value),
        )
    } else {
        entry.value.clone()
    };
    settings.push(EffectiveSettingView {
        key: key.to_owned(),
        value,
        source: entry.source.clone(),
        target: entry.target.clone(),
        policy_limit: entry.policy_limit.clone(),
        desired_revision: format!("rev {}", entry.desired_rev),
        applied_revision: format!("rev {}", entry.applied_rev),
        pending,
        conflict: entry.conflict.clone(),
    });
}

#[allow(clippy::too_many_arguments)]
fn default_setting_value(
    home: &Coordinator,
    node: &NodeKey,
    machine: &str,
    key: &str,
    profile: Profile,
    discovered_drivers: &[String],
    worker_profiles: &[orbist_protocol::workload::Profile],
    local_logins: &[String],
) -> Result<(String, String), ReplicaError> {
    orbist_trace::skip!("Computes a default effective setting value for a machine");
    Ok(match key {
        "Harness" => {
            if let Some(p) = worker_profiles.first() {
                (p.driver.clone(), "worker report".to_owned())
            } else if !discovered_drivers.is_empty() {
                (discovered_drivers.join(", "), "driver probe".to_owned())
            } else {
                ("auto".to_owned(), "defaults".to_owned())
            }
        }
        "Account" => {
            if !worker_profiles.is_empty() {
                let accounts: Vec<_> = worker_profiles.iter().map(|p| p.account.as_str()).collect();
                (accounts.join(", "), "account reference".to_owned())
            } else if !local_logins.is_empty() {
                (local_logins.join(", "), "local custody".to_owned())
            } else {
                ("unassigned".to_owned(), "defaults".to_owned())
            }
        }
        "Permission" => {
            let level = match profile {
                Profile::Personal => "Personal (full project grants)",
                Profile::Worker => "Worker (scoped project grants)",
                Profile::Restricted => "Restricted (no secrets, task only)",
            };
            (level.to_owned(), format!("profile.{profile:?}"))
        }
        "Routing" => {
            let mode = super::participation(home, node)?;
            (format!("{mode:?}"), format!("device.{machine}"))
        }
        _ => ("default".to_owned(), "machine default".to_owned()),
    })
}

fn machine_inputs(
    home: &Coordinator,
    node: &NodeKey,
) -> (
    Vec<String>,
    Vec<orbist_protocol::workload::Profile>,
    Vec<String>,
) {
    orbist_trace::skip!("Read existing driver, profile and login layers");
    let discovered_drivers: Vec<String> = home
        .driver_reports()
        .find(|(peer, _)| &peer.node_key == node)
        .map_or_else(Vec::new, |(_, drivers)| {
            drivers
                .iter()
                .map(|driver| format!("{} {}", driver.command, driver.version))
                .collect()
        });
    let worker_profiles: Vec<_> = home
        .worker_profiles()
        .find(|(peer, _, _, _)| *peer == node)
        .map_or_else(Vec::new, |(_, profiles, _, _)| profiles.to_vec());
    let local_logins: Vec<_> = if node == &home.identity().node_key {
        crate::journal::list::<crate::execution::Login>(home, "login/")
            .unwrap_or_default()
            .into_iter()
            .map(|login| format!("{} ({})", login.account, login.provider))
            .collect()
    } else {
        Vec::new()
    };

    (discovered_drivers, worker_profiles, local_logins)
}

pub fn machine_configuration(
    home: &Coordinator,
    target: &str,
) -> Result<MachineConfigurationView, ReplicaError> {
    orbist_trace::skip!("Read-only projection of per-machine effective configuration");
    let node = super::resolve_member(home, target).unwrap_or_else(|| {
        if target == "This computer" || target == home.identity().device_name || target.is_empty() {
            home.identity().node_key.clone()
        } else {
            NodeKey(target.to_owned())
        }
    });
    let machine = machine_label(home, &node);
    let record = load_record(home, &node)?;
    let profile = member_profile(home, &node)?;
    let desired_rev = record.desired_rev.max(1);
    let applied_rev = record.applied_rev.max(1).min(desired_rev);

    let (discovered_drivers, worker_profiles, local_logins) = machine_inputs(home, &node);
    let mut settings = Vec::new();
    let mut pending_settings = Vec::new();
    let mut conflicts = Vec::new();

    for key in SETTING_KEYS {
        if let Some(entry) = record.overrides.get(key) {
            push_override_view(
                key,
                entry,
                true,
                &mut settings,
                &mut pending_settings,
                &mut conflicts,
            );
        } else {
            let (value, source) = default_setting_value(
                home,
                &node,
                &machine,
                key,
                profile,
                &discovered_drivers,
                &worker_profiles,
                &local_logins,
            )?;
            settings.push(EffectiveSettingView {
                key: key.to_owned(),
                value,
                source,
                target: machine.clone(),
                policy_limit: None,
                desired_revision: format!("rev {desired_rev}"),
                applied_revision: format!("rev {applied_rev}"),
                pending: false,
                conflict: None,
            });
        }
    }

    for (key, entry) in &record.overrides {
        if !SETTING_KEYS.contains(&key.as_str()) && !matches!(key.as_str(), "Preset" | "Cap") {
            push_override_view(
                key,
                entry,
                false,
                &mut settings,
                &mut pending_settings,
                &mut conflicts,
            );
        }
    }

    if node == home.identity().node_key
        || home
            .capabilities(&node)
            .contains(orbist_protocol::control::SETTINGS)
    {
        for row in super::super::machine::device_layers(home, &node)?.into_values() {
            if row.pending {
                pending_settings.push(row.key.clone());
            }
            settings.push(row);
        }
    }
    Ok(MachineConfigurationView {
        node,
        machine,
        desired_revision: format!("rev {desired_rev}"),
        applied_revision: format!("rev {applied_rev}"),
        pending_settings,
        settings,
        conflicts,
        standalone_homes: record.standalone_homes,
    })
}

pub fn machine_configurations(
    home: &Coordinator,
) -> Result<Vec<MachineConfigurationView>, ReplicaError> {
    orbist_trace::skip!("Read-only assembly of all per-machine configuration views");
    let mut views = vec![machine_configuration(home, &home.identity().node_key.0)?];
    for node in home.member_nodes() {
        if *node == home.identity().node_key {
            continue;
        }
        if home
            .status(node, home.now())
            .is_some_and(|status| status.liveness == Liveness::Revoked)
        {
            continue;
        }
        views.push(machine_configuration(home, &node.0)?);
    }
    Ok(views)
}

pub fn pending_revision_for_task(
    home: &Coordinator,
    node: &NodeKey,
    task: &work::Task,
) -> Result<Option<String>, ReplicaError> {
    orbist_trace::skip!("Checks whether a task depends on an unapplied setting on a target worker");
    let config = machine_configuration(home, &node.0)?;
    if config.pending_settings.is_empty() {
        return Ok(None);
    }
    let needs = task_needs(home, &task.id.0)?;
    for key in &config.pending_settings {
        if needs.iter().any(|need| need.eq_ignore_ascii_case(key))
            || task
                .input
                .to_ascii_lowercase()
                .contains(&format!("requires {}", key.to_ascii_lowercase()))
        {
            return Ok(Some(key.clone()));
        }
    }
    Ok(None)
}
