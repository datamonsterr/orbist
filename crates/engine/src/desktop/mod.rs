mod activity;
mod approvals;
mod cards;
mod catalog;
mod checkpoints;
mod commands;
mod decisions;
pub mod fleet;
mod host;
mod journal;
pub mod machine;
mod projects;
mod records;
mod restore;
mod routes;
pub(crate) mod runner;
pub use routes::{RouteDetails, latest_route, route_details};

pub use activity::{
    CostKind, DailyUsage, HostProcesses, Member, Spend, Trace, check_jobs, jobs, members,
    remove_job, spends, traces, usage_by_day,
};
pub use approvals::{
    Approval, Ruled, approve_proxy, decide, decide_approval, decide_approval_always,
    decide_waiting, load_policy, pending_approvals, permissions, request_approval, revoke_grant,
};
pub use cards::{pin_note, pinned_notes, project_cards, task_cards, unpin_note, upgrade_card};
pub use catalog::{
    Account, AccountChange, Listed, Rule, Runbook, Secret, Slot, accounts, change_account,
    integrations, refresh_account_versions, remove_integration, remove_rule, remove_secret, rules,
    runbooks, save_rule, save_rule_at, save_secret, secrets, slots,
};
pub use checkpoints::{
    CaptureError, RecoveryView, capture_run, capture_runs, checkpoint_result, recovery_summary,
    recovery_view,
};
pub use commands::{
    HEAVY_SCOPE, allow_task_commands, applied_device_settings, apply_device_setting,
    export_history, heavy_status, run_task_command, start_heavy_command, stop_heavy_job,
};
pub use decisions::{Decision, answer, decisions, record_decision};
pub(crate) use host::working;
pub use host::{
    Order, Run, RunState, Setup, choose_login, dispatch_recovery, drive, drive_checked, login_mode,
    note_session, observation, prepare_runs, publish_report, queue_run, recover_runs, resume_pools,
    runs, scrubbed, settle_run, system_logins, task_of,
};
pub use journal::Journal;
pub use projects::{
    AssignError, Destination, Navigation, Project, Settings, all_projects, assign, navigate,
    navigation, projects, publish_summary, save_project, summaries,
};
pub use records::{
    Author, Call, Proposal, Turn, approve_proposal, dismiss_proposal, identity_of,
    pending_proposals, propose_runbook, record_turn, save_identity, turns,
};
pub use restore::restore_checkpoint;
pub use runner::{
    RuleEvent, RuleRun, RunnerError, declaration_matches, default_branch, next_run, note_run,
    pause_runner_rule, rule_paused, rule_runs, run_rules,
};

pub fn install_revision(
    data: &std::path::Path,
    revision: u64,
    values: &orbist_protocol::control::Values,
) -> Result<(), String> {
    orbist_trace::skip!("apply_device_setting records each verified receipt");
    if values.is_empty() || values.iter().any(|(k, v)| !k.choices().contains(v)) {
        return Err("unsupported setting".into());
    }
    for (key, value) in values {
        let name = format!("device.{key:?}");
        let value = format!("{value:?}");
        let receipt = apply_device_setting(data, &name, revision, &value)?;
        if receipt.revision != revision || receipt.value != value {
            return Err("Edited elsewhere — review".into());
        }
    }
    Ok(())
}

pub fn installed_setting(
    data: &std::path::Path,
    key: orbist_protocol::control::SettingKey,
) -> Result<Option<orbist_protocol::control::SettingValue>, String> {
    orbist_trace::skip!("Read verified typed receipt without exposing installation values");
    let name = format!("device.{key:?}");
    applied_device_settings(data)?
        .into_iter()
        .find(|row| row.name == name)
        .map(|row| {
            key.choices()
                .iter()
                .copied()
                .find(|value| format!("{value:?}") == row.value)
                .ok_or_else(|| "unsupported setting".to_owned())
        })
        .transpose()
}
