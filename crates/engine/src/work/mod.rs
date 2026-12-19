mod advice;
pub mod artifacts;
mod automation;
mod background;
mod browsers;
mod cards;
mod cleanup;
mod conversations;
mod copies;
mod crew;
mod delivery;
mod drift;
mod evidence;
mod heavy;
mod inbox;
mod intake;
mod integrations;
mod media;
mod memory;
mod notifications;
mod outside;
mod preferences;
mod projects;
mod questions;
mod registry;
mod resources;
mod retention;
mod spec;
mod spent;
mod sweep;
mod system;
mod tools;
mod turns;

pub use advice::{
    Advice, Interaction, Suggestion, correct, dismiss, note_correction, note_failure, suggestions,
};
pub use artifacts::{
    ArtifactError, Installed, ListedArtifact, Manifest, describe_bytes, install_artifact, list_all,
    open_artifact, read_confined, release_artifact, share_artifact, share_file, snapshot,
    stage_chunk,
};
pub use automation::{
    DeclaredRule, RuleError, approve_rule, effective_rule, pause_all, pause_rule, preview,
    run_history, schedule, tick,
};
pub use automation::{all_paused, pause_once};
pub use background::{
    BeforeOnly, DetachedShell, Finished, HeavyState, Running, heavy_running, heavy_state,
    stop_heavy,
};
pub use browsers::{
    Browser, BrowserError, BrowserState, Page, browse, browser_holder, browser_state,
    complete_sign_in, deliver_input, grant_site, queue_input, return_control, revoke_site,
    take_control,
};
pub use cards::{
    Card, CardDecision, CardError, answer_card, card_decisions, publish_card, seen_card,
    seen_cards, unread_cards, withhold_cards,
};
pub use cleanup::{Target, confirm_cleanup, pending_cleanup, settle_cleanup};
pub use conversations::{
    Session, instruct, instructions, replace_session, select, selected, session,
};
pub use copies::{Unprepared, isolate_copy, prepare_copy};
pub use crew::{
    CrewError, Outcome, Progress, Report, TaskPlanInfo, advance_plans_for_task, is_task_backlogged,
    is_task_blocked, open_plan, plan, report, resolve_step, review_view, reviews, revise_plan,
    run_plan, set_task_backlog, task_plan_info,
};
pub use delivery::{
    DeliveryError, Waiting, delivery_evidence, head, mergeable, propose_head, record_review,
    record_verification, request_review, verified_head,
};
pub use drift::{
    Drift, DriftScan, Reading, Sources, apply_drift_scan, clear_drift, drifts, scan_drift,
    spec_drift, store_drift,
};
pub(crate) use evidence::definition;
pub use evidence::{
    Resume, criteria, evidence, finish_task, finish_verified, finished_tasks, intend_edit,
    record_check, require, resume_point,
};
pub use heavy::{
    HeavyConfig, HeavyJob, HeavyReport, HeavyStatus, HostLoadProbe, Load, LoadProbe, Platform,
    ServiceAction, ServiceActionError, ServiceReport, ShellHooks, allowlist_matches,
    execute_host_service_action, heavy_allowlist, heavy_config, last_heavy_status, run_heavy,
    run_heavy_command, run_heavy_command_with, run_service_action, service_actions, service_report,
    set_heavy_allowlist, set_heavy_config,
};
pub use inbox::{
    SteerError, acknowledge, authorize, generation, inbox, pending, receive, steer, switch_model,
};
pub use intake::{
    Receipt, SubmitError, Task, Turn, TurnKind, Unusable, draft, history, receipt_exists, submit,
    submit_at, tasks, turns_for_targets,
};
pub use integrations::{
    Configured, Health, Integration, IntegrationError, Reachable, configure_integration,
    enable_action, enable_integration, integration_actions, integration_health, invoke_integration,
    set_integration_policy,
};
pub use integrations::{
    IntegrationStatus, integration_statuses, probe_integrations, record_integration_check,
};
pub use media::{
    MediaError, MediaProvider, configure_media_provider, invoke_media_provider,
    invoke_media_provider_with, media_provider, media_providers, withdraw_media_provider,
};
pub use memory::{
    BUILT_IN, MemoryError, Runbook, applicable, built_in_runbooks, copy_runbook, correct_context,
    enable_runbook, recall, remember, save_runbook, shared_context, teach,
};
pub use notifications::{
    Link, NoticeState, PublishError, back, choose, compose, follow, notice, notice_state, path,
    publish, settle_notice,
};
pub use outside::{
    InboxEntry, OutsideError, OutsideEvent, admit_rule, outside_inbox, receive_event,
    receive_webhook, set_intake_rule,
};
pub use preferences::{
    ActivePreference, Reach, active_preferences, approve_preference, preference_learning,
    preference_prompt, preferences, promote_preference, set_preference_learning, undo_preference,
};
pub use projects::{
    Brief, Dispatch, Dispatched, Hold, allows, assign_placed, brief, create_project, dispatch_task,
    grant, grants, last_brief, move_task, project_enabled, remember_decision, restrict_project,
    retarget_project, revoke_grants, start_task, task_summary,
};
pub use questions::{ReplyError, block, blocked, reply, resumed};
pub(crate) use registry::owns_folder;
pub use registry::{
    RegistryError, RemovalScope, RepositoryInfo, WorkspaceRecord, active_workspace, add_repository,
    cancel_setup, create_workspace, finish_setup, git_target, local_folder, move_repository,
    project_workspace, register, registered, removal_scope, remove_project, remove_repository,
    repository_identity, repository_info, run_git, select_repository, spec_folder,
    switch_workspace, workspaces,
};
pub use resources::{
    Entry, Kind, ORBIST_CONFIG, Recalled, Skill, Source, collections, enable_collection,
    home_instructions, knowledge_used, note_knowledge_used, recall_entries, remove_entry,
    resolve_skills, save_entry, skill_bank,
};
pub use retention::{
    close_task, finished_at, history_export, is_pinned, mark_delivered, pin_task, retain_tasks,
};
pub use spec::{
    Layout, Published, SpecError, layout, maintenance, private_instructions, project_layout,
    publish_project_outcome, publish_spec, record_outcome, replace_spec, save_instructions,
    set_maintenance, set_spec_location, shared_instructions, spec_digest, spec_location,
};
pub use spent::{SpentError, answer_spent, hold_spent, spent_decisions};
pub use sweep::{Kept, Swept, sweep_copies};
pub use system::{Busy, Limits, admit};
pub use tools::{
    CommandLimits, CommandRecord, LocalShell, Observer, Ran, Shell, Stop, ToolError,
    allow_commands, allow_limited_commands, command_record, run_command, run_observed,
    withdraw_commands,
};
pub use turns::{
    Attached, Binding, FollowError, attach, bind_worktree, checkpoint_turn, expire_session,
    finish_turn, follow_worktree, turn_completed,
};
pub(crate) use turns::{git, git_bytes};
