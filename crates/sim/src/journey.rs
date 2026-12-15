use std::collections::BTreeMap;

use orbist_domain::tasks::TaskId;
use orbist_engine::execution::{
    CustodyError, GrantError, Handle, grant_holds, record_done, require_grant, task_trail,
};
use orbist_engine::execution::{
    Refused, Request, Scrubber, held_reason, payload, policy_revision, redeem, setting,
};
use orbist_engine::work::Attached;
use orbist_fleet::{CONSENT_GATE, Coordinator};
use orbist_net::Transport;
use orbist_protocol::{NodeKey, TailnetId, Timestamp};
use secrecy::SecretString;

use crate::{
    Sim,
    world::{FAILED, SECRET, World},
};

mod adapter;
mod artifacts;
mod briefs;
mod browsers;
mod capacity;
mod context;
pub(crate) mod copies;
pub(crate) mod devices;
pub(crate) mod execution;
mod explain;
pub(crate) mod fixes;
mod movement;
mod native;
mod notices;
pub(crate) mod operations;
mod outside;
mod placement;
mod pools;
mod preferences;
mod quota;
pub(crate) mod recovery;
mod releases;
mod service;
pub(crate) mod settings;
mod spent;
pub(crate) mod steering;
mod tools;
mod turns;
pub(crate) mod updates;
pub(crate) mod viewers;
mod voting;
mod work;

#[derive(Debug, thiserror::Error)]
#[error("unsupported simulation operation: {0}")]
pub struct Unsupported(pub &'static str);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action<'a> {
    PoolWindow(&'a str, &'a str, &'a str, u64, u64),
    RateHeader(&'a str, &'a str, u64, u64),
    AccountMetric(&'a str, &'a str, &'a str),
    SelectAccount(&'a str, &'a str, &'a str),
    CutOff(&'a str, &'a str),
    NextTurn(&'a str),
    RaceCrew(&'a str, &'a str, &'a str),
    SaveProgress(&'a str, &'a str),
    Reboot,
    CloseWindow,
    OpenWindow,
    InterruptSave(&'a str, &'a str, &'a str),
    Account(&'a str, &'a str),
    BindRole(&'a str, &'a str, &'a str, &'a str),
    UseOn(&'a str, &'a str),
    ProjectTask(&'a str, &'a str),
    ModelList(&'a str, &'a str),
    RouteJob(&'a str, &'a str, &'a str, &'a str),
    RouteOption(&'a str, &'a str, &'a str),
    Estimate(&'a str, &'a str),
    AdvanceMove(&'a str),
    AdvanceTask(&'a str, &'a str),
    Answer(&'a str, &'a str),
    Apply(&'a str),
    Approve(&'a str, &'a str),
    Ask(&'a str, &'a str, &'a str),
    Attach(&'a str),
    Back,
    Batch(&'a str),
    Block(&'a str, &'a str),
    Brief(&'a str),
    Browse(&'a str, &'a str),
    Check(&'a str, &'a str),
    Checkpoint(&'a str),
    Claim(&'a str),
    Close(&'a str),
    Commit(&'a str),
    Configure(&'a str, &'a str),
    ConfirmReset(&'a str),
    Consume(&'a str),
    Copy(&'a str, &'a str),
    CrashAt(&'a str),
    CreateProject(&'a str, &'a str),
    Delete(&'a str),
    Deliver(&'a str),
    Demand(&'a str, &'a str, &'a str),
    NativeRuntime(&'a str),
    LoginLease(&'a str, &'a str, u64),
    RaceLeaseTransfers(&'a str, &'a str, &'a str),
    UseLoginEpoch(&'a str, u64),
    CodexHome(&'a str, &'a str),
    Discover(&'a str),
    Dispatch(&'a str, &'a str),
    Draft(&'a str, &'a str),
    Edit(&'a str, &'a str),
    Emit(&'a str, &'a str, &'a str),
    Enroll(&'a str, &'a str),
    ExpireSession(&'a str),
    Fault(&'a str),
    Fence(&'a str),
    Finish(&'a str),
    Flood(&'a str),
    Follow(&'a str, &'a str, &'a str),
    Grant(&'a str, &'a str),
    Handoff(&'a str),
    HeadlessJoin(&'a str, &'a str),
    Hold(&'a str, &'a str),
    IdentityFault(&'a str),
    ImportLogin(&'a str, &'a str, &'a str),
    Instruct(&'a str, &'a str),
    IntakeRule(&'a str, &'a str),
    Invoke(&'a str, &'a str),
    Launch(&'a str),
    LaunchAgent(&'a str, &'a str),
    Limit(&'a str, &'a str, &'a str),
    LoginFixture(&'a str, &'a str, &'a str),
    LoseRecord(&'a str),
    ManualRecovery(&'a str),
    McpBudget(&'a str, usize, usize),
    Measure(&'a str, &'a str),
    MoveHome(&'a str),
    MoveTask(&'a str, &'a str),
    Mutate(&'a str, &'a str),
    OpenFile(&'a str),
    OpenHistory(&'a str),
    Pause(&'a str),
    Pin(&'a str, &'a str, &'a str, &'a str),
    Place(&'a str, &'a str),
    Prepare(&'a str),
    Promote,
    PromotePreference(&'a str),
    ProviderMode(&'a str, &'a str),
    Publish(&'a str, &'a str),
    QueueInput(&'a str, &'a str),
    Quota(&'a str, &'a str, &'a str),
    RaceAnswers(&'a str, &'a str, &'a str),
    RaceCalls(&'a str, &'a str, &'a str),
    RaceElection(&'a str),
    RaceLease(&'a str, &'a str, &'a str),
    Rebalance,
    Reconcile(&'a str),
    Record(&'a str, &'a str),
    RefreshLogin(&'a str, u64),
    Release(&'a str, &'a str),
    ReleaseUnstarted(&'a str, &'a str),
    Rename(&'a str, &'a str),
    ReplaceSession(&'a str),
    Replay(&'a str),
    Reply(&'a str, &'a str),
    Require(&'a str, &'a str),
    Resolve(&'a str, &'a str),
    Restore(&'a str),
    Restrict(&'a str, &'a str),
    RetryOn(&'a str, &'a str),
    Return(&'a str),
    Review(&'a str, &'a str),
    Revoke(&'a str),
    Seen(&'a str, &'a str),
    Select(&'a str),
    SignIn(&'a str, &'a str),
    Slots(&'a str, &'a str),
    Spend(&'a str, &'a str, &'a str),
    Stage(&'a str),
    Start(&'a str, &'a str),
    Steer(&'a str, &'a str),
    Suggest(&'a str, &'a str),
    SwitchLogin(&'a str, &'a str, &'a str),
    SwitchModel(&'a str, &'a str),
    Take(&'a str),
    TransferLease(&'a str, &'a str, u64),
    Turn(&'a str, &'a str),
    Update(&'a str, &'a str),
    Installed(&'a str, &'a str, &'a str),
    OfferUpdate(&'a str, &'a str),
    Updater(&'a str),
    UpdateFault(&'a str),
    UpdateChange(&'a str, &'a str, &'a str, Option<u32>),
    UpdateProfile(&'a str, &'a str),
    Workspace(&'a str, &'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Record<'a> {
    PoolWindows(&'a str, &'a str),
    AccountRank(&'a str),
    SelectionTokens,
    SwitchOffers(&'a str),
    TurnBindings(&'a str),
    ServiceStarts,
    ResumedFrom,
    ActiveAttempts,
    Account(&'a str),
    Accounts,
    RoleBinding(&'a str),
    AvailableModels(&'a str),
    RouteExplanation(&'a str),
    UsageReport,
    Acknowledged,
    AcpRequests(&'a str),
    AgentBinding(&'a str),
    Applied(&'a str),
    Attempts,
    AuthorityEvents,
    Blocked(&'a str),
    Brief,
    ChangedFiles,
    Charges(&'a str),
    Checkpoints,
    Completed,
    Conflict(&'a str),
    Consumed,
    Conversation(&'a str),
    Cookies(&'a str),
    Decisions,
    Disclosures,
    DiscoveredDrivers,
    ExternalProcesses,
    LoginHolder(&'a str),
    LoginEpoch(&'a str),
    DriverCalls(&'a str),
    Draft(&'a str),
    Driver(&'a str),
    Effects,
    Evidence(&'a str),
    Fallbacks,
    Fenced,
    File(&'a str),
    Focus,
    Frames(&'a str),
    Grants(&'a str),
    Held,
    Inbox(&'a str),
    Inputs(&'a str),
    Judgments,
    Instructions(&'a str),
    Journal(&'a str),
    LastConfirmed,
    LastContact,
    Launches,
    LeaseHolder(&'a str),
    LiveTokens(&'a str),
    LoginMode(&'a str),
    Logs,
    McpTools(&'a str),
    Model(&'a str),
    MoveStage,
    Nearby,
    Notice,
    Owner(&'a str),
    Paired(&'a str),
    Peak(&'a str),
    PeakWriters,
    Pending,
    Preferences(&'a str),
    Progress(&'a str),
    Prompts,
    ProviderMode(&'a str),
    Queue,
    Recall(&'a str),
    Receipts(&'a str),
    ReceiverProgress,
    Recovery(&'a str),
    Refusals,
    Remaining(&'a str),
    Replicated,
    Requests,
    Reused(&'a str),
    Reserved(&'a str),
    Results,
    Resumes(&'a str),
    Running,
    Selection(&'a str),
    Session(&'a str),
    SharedState(&'a str),
    Staged,
    Steps,
    Tasks(&'a str),
    ToolBudget(&'a str),
    Transfer,
    Unread,
    OrbistVersion,
    UpdateData,
    UpdateEvents,
    UpdateStatus,
    UpdateCard(&'a str),
    UpdateHistory(&'a str),
    UpdateOpens,
    UpdateRollout,
    Verified(&'a str),
    Version,
    Votes,
    Writers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    System,
    BuiltIn,
}

impl Sim {
    pub fn live(_backend: Backend) -> Result<Self, Unsupported> {
        if std::env::var("ORBIST_TAILNET").as_deref() != Ok("1") {
            return Err(Unsupported("tailnet disabled"));
        }
        Err(Unsupported("live tailnet fleet"))
    }
}
impl Sim {
    fn redeem_secret(
        &mut self,
        device: &str,
        task: &str,
        effect: &str,
    ) -> Result<bool, Unsupported> {
        let mut peer = self
            .nodes
            .get(device)
            .map(|node| node.transport.local_identity().clone())
            .ok_or(Unsupported("unknown device"))?;
        let handle = Handle {
            secret: SECRET.to_owned(),
            recipient: peer.node_key.clone(),
            scope: self
                .world
                .bound
                .get(effect)
                .map_or(task, String::as_str)
                .to_owned(),
            expires_at: Timestamp(u64::MAX),
        };
        match self.world.faults.get(device).map(String::as_str) {
            Some("unsupported gate") => self
                .coordinator
                .withdraw_capability(&peer.node_key, CONSENT_GATE)
                .map_err(|_| FAILED)?,
            Some("wrong pin") => peer.node_key = NodeKey("node-impostor".to_owned()),
            Some("foreign tailnet") => peer.tailnet_id = TailnetId("other".to_owned()),
            Some(_) => return Err(Unsupported("identity fault")),
            None => {}
        }
        self.log_redemption(task)?;
        let journal = self.world.journal(device)?;
        let revision = policy_revision(&journal, effect).map_err(|_| FAILED)?;
        self.world.operations.pin(effect, &peer.node_key.0);
        let operation = self.world.operations.operation(effect, revision);
        let request = Request {
            effect,
            operation: &operation,
            peer: &peer,
            now: self.now,
        };
        let refusal = match redeem(
            &journal,
            &request,
            &mut self.world.custodian,
            &self.coordinator,
            task,
            &handle,
        ) {
            Ok(_) => return Ok(true),
            Err(Refused::Custody(CustodyError::Gate)) => "unsupported gate",
            Err(Refused::Custody(CustodyError::Enrollment)) => "wrong pin",
            Err(Refused::Custody(CustodyError::Tailnet)) => "foreign tailnet",
            Err(Refused::Custody(CustodyError::Scope)) => "different task",
            Err(_) => return Err(FAILED),
        };
        self.world.refuse(device, refusal)?;
        Ok(false)
    }

    fn log_redemption(&mut self, task: &str) -> Result<(), Unsupported> {
        let environment = setting(&self.world.journal(&self.world.home)?, "env")
            .map_err(|_| FAILED)?
            .value
            .unwrap_or_default();
        let scrubber =
            Scrubber::new([SecretString::from(environment.clone())]).map_err(|_| FAILED)?;
        let line = scrubber.text(&format!("redeem {task} env={environment}"));
        self.world
            .log
            .push(line.value().as_str().unwrap_or_default().to_owned());
        Ok(())
    }

    fn disclosures(&self, device: &str) -> Result<Vec<String>, Unsupported> {
        let key = self
            .nodes
            .get(device)
            .map(|node| node.transport.local_identity().node_key.clone())
            .ok_or(Unsupported("unknown device"))?;
        let redeemed = self
            .world
            .custodian
            .history()
            .iter()
            .filter(|disclosure| disclosure.node == key)
            .map(|disclosure| disclosure.secret.clone());
        let payload = self.world.payloads.get(device).into_iter().flatten();
        Ok(redeemed.chain(payload.cloned()).collect())
    }

    fn is_task(&self, subject: &str) -> bool {
        self.world
            .orders
            .iter()
            .any(|(_, order)| order.attempt.task_id.0 == subject)
    }

    fn coordinate(&mut self, device: &str, action: Action<'_>) -> Result<bool, Unsupported> {
        match action {
            Action::Invoke(task, effect)
                if effect.starts_with(SECRET) && !self.redeem_secret(device, task, effect)? => {}
            Action::CreateProject(name, summary) => self.create_project(name, summary)?,
            Action::Turn(task, text) => self.turn(device, task, text)?,
            Action::Require(task, need) if self.require_access(task, need) => {}
            Action::Require(task, criterion) => self.require(task, criterion)?,
            Action::Check(task, result)
                if self
                    .world
                    .orders
                    .iter()
                    .any(|(_, order)| order.attempt.task_id.0 == task) =>
            {
                self.check_task(device, task, result)?;
            }
            Action::Finish(task) => {
                self.finish(device, task)?;
                self.release(task)?;
            }
            Action::Reconcile(task) if self.resume_fix(task)? => {}
            Action::Edit(name, content) if self.assigned_task(device).is_some() => {
                let task = self.assigned_task(device).ok_or(FAILED)?;
                self.edit_source(device, &task, name, content)?;
            }
            Action::ExpireSession(actor) => self.expire_session(actor)?,
            Action::Steer(task, text) => self.steer(device, task, text)?,
            Action::Deliver(task) => self.deliver_steering(task)?,
            Action::SwitchModel(task, _) => self.switch_model(task)?,
            Action::OpenHistory(name) => self.open_history(device, name)?,
            Action::Check(subject, outcome)
                if !self.world.orders.is_empty() && !self.is_task(subject) =>
            {
                self.remember(subject, outcome)?;
            }
            Action::Resolve(task, decision) if self.is_task(task) => {
                let id = TaskId(task.to_owned());
                orbist_engine::work::remember_decision(&mut self.coordinator, &id, decision)
                    .map_err(|_| FAILED)?;
            }
            Action::Suggest(tab, preference) => self.suggest(device, tab, preference)?,
            Action::PromotePreference(preference) => {
                self.world.prompts.push(preference.to_owned());
            }
            Action::Approve(preference, "personal") => {
                self.promote_personal(device, preference)?;
            }
            Action::Grant(task, site) if site.starts_with("private") => {
                self.grant_private_site(task, site)?;
            }
            Action::Browse(task, site) => self.browse(device, task, site)?,
            Action::SignIn(account, "accept") => self.sign_in(device, account),
            Action::Revoke(machine) if self.nodes.contains_key(machine) => {
                orbist_engine::work::revoke_grants(&mut self.coordinator, machine)
                    .map_err(|_| FAILED)?;
            }
            Action::Hold(task, "spent") => {
                orbist_engine::work::hold_spent(&mut self.coordinator, &TaskId(task.to_owned()))
                    .map_err(|_| FAILED)?;
            }
            Action::RaceAnswers(task, first, second) => self.race_answers(task, first, second)?,
            Action::Replay(task) if self.answer_again(device, task)? => {}
            Action::Hold(task, _) => self.hold_task(task)?,
            Action::Quota(account, window, remaining) => {
                self.report_allowance(device, account, window, remaining)?;
            }
            Action::Spend(account, charge, amount) => self.charge(account, charge, amount)?,
            Action::Replay(charge) if self.recharge(charge)? => {}
            Action::Replay(correction) if self.send_correction(device, correction)? => {}
            Action::Replay(_) if self.resend(device)? => {}
            Action::Restrict(subject, reason) if self.nodes.contains_key(subject) => {
                self.restrict_device(subject, reason)?;
            }
            Action::Brief(_) => self.brief(device)?,
            Action::Dispatch(project, task) => self.dispatch(device, project, task)?,
            Action::Fault(fault) => self.fault(device, fault)?,
            Action::Restrict(subject, reason)
                if !self.world.gated.contains(subject)
                    && (operations::consent(reason).is_none()
                        || self.world.is_project(subject)) =>
            {
                self.restrict_project(subject, reason)?;
            }
            Action::Grant(subject, capability) => {
                self.grant_subject(subject, capability)?;
                return Ok(false);
            }
            Action::Start(task, worker) => self.start(device, task, worker)?,
            Action::Publish(id, _) => {
                self.publish(device, id);
            }
            Action::Follow(tab, task, notice) => self.follow(device, tab, task, notice)?,
            Action::Back => self.back(device)?,
            Action::Block(task, question) => self.block(task, question)?,
            Action::Resolve(id, event) if self.settle_notice(id, event)? => {}
            Action::Close(_) => {}
            Action::Reply(task, question) => self.reply(task, question)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn identify(&mut self) {
        self.world.peers = self
            .nodes
            .iter()
            .map(|(name, node)| (name.clone(), node.transport.local_identity().clone()))
            .collect();
        self.world
            .peers
            .insert(self.home.clone(), self.coordinator.identity().clone());
    }

    pub fn act(&mut self, device: &str, action: Action<'_>) -> Result<(), Unsupported> {
        self.world.now = self.now;
        self.identify();
        if matches!(action, Action::Require(..)) {
            self.follow_leader(device);
        }
        if self.updating(device, action)?
            || self.tool(device, action)?
            || self.outside(device, action)?
            || self.recover_launch(action)?
            || self.view(device, action)?
            || self.connect(device, action)?
            || self.copying(device, action)?
            || self.vote(device, action)?
            || self.relocate(device, action)?
            || self.release_step(device, action)?
            || self.change(device, action)?
            || self.explain(action)?
            || self.pool(action)?
            || self.serve(device, action)?
            || self.run_native(device, action)?
            || self.allocate(device, action)?
            || self.control_browser(device, action)?
            || self.artifact(device, action)?
            || self.coordinate(device, action)?
            || self.keep_file(device, action)?
        {
            return Ok(());
        }
        let world = &mut self.world;
        match action {
            Action::Ask(tab, kind, text) => {
                work::ask(world, &mut self.coordinator, device, tab, kind, text)
            }
            Action::Draft(tab, text) => {
                work::save_draft(world, &mut self.coordinator, device, tab, text)
            }
            Action::Instruct(tab, reference) => {
                work::instruct(world, &mut self.coordinator, tab, reference)
            }
            Action::Select(tab) => work::select(world, &mut self.coordinator, device, tab),
            Action::ReplaceSession(tab) => work::replace_session(world, &mut self.coordinator, tab),
            Action::Configure(name, value) => world.configure(device, name, value),
            Action::Resolve(name, value) => world.resolve_setting(device, name, value),
            Action::Replay(id) if id.starts_with("receipt:") => {
                self.replay_receipt(id.trim_start_matches("receipt:"))
            }
            Action::Workspace(kind, _) => world.checkpoints.create(device, kind == "git"),
            Action::Edit(name, content) => world.checkpoints.edit(device, name, content),
            Action::Delete(name) => world.checkpoints.delete(device, name),
            Action::Rename(from, to) => world.checkpoints.rename(device, from, to),
            Action::Stage(name) => world.checkpoints.stage(device, name),
            Action::Commit(message) => world.checkpoints.commit(device, message),
            Action::Checkpoint(_) => world.checkpoints.checkpoint(device),
            Action::Restore(_) => world.checkpoints.restore(device),
            Action::Fence(prior) => world.fence_off(device, prior),
            Action::ManualRecovery(proof) => world.recover(device, proof == "confirmed"),
            Action::Promote => world.promote(device),
            Action::Record(item, task) => world.record_item(device, item, task),
            Action::Approve(approval, mode) => world.grant(device, approval, mode),
            Action::Consume(approval) => world.consume(device, approval),
            Action::Revoke(approval) => world.withdraw(device, approval),
            Action::Replay(id) => world.replay(&self.coordinator, device, id),
            Action::CrashAt(point) => {
                world.service.crash_at(device, point);
                Ok(())
            }
            Action::Invoke(task, effect)
                if !granted(world, &self.coordinator, device, task, effect)? =>
            {
                Ok(())
            }
            Action::Invoke(task, effect) => {
                let journal = world.journal(&world.home)?;
                let payload =
                    payload(&journal, &self.coordinator, device, task).map_err(|_| FAILED)?;
                world.payloads.insert(device.to_owned(), payload);
                execution::invoke(world, &self.coordinator, device, task, effect)?;
                completed(world, task, effect)
            }
            Action::Grant(task, capability) => {
                world.bound.insert(capability.to_owned(), task.to_owned());
                world.grant(device, capability, task)
            }
            Action::Restrict(effect, change) => match operations::consent(change) {
                Some(outcome) => world.withhold(device, effect, outcome),
                None => execution::restrict(world, device, effect, change),
            },
            Action::Mutate(effect, change) => world.mutate(device, effect, change),
            Action::IdentityFault(fault) => {
                world.faults.insert(device.to_owned(), fault.to_owned());
                Ok(())
            }
            Action::Reconcile(effect) => execution::settle(world, device, effect),
            Action::RaceCalls(effect, first, second) => {
                execution::invoke(world, &self.coordinator, first, "t", effect)?;
                execution::invoke(world, &self.coordinator, second, "t", effect)
            }
            _ => Err(Unsupported("action")),
        }
    }

    pub fn history(&self, device: &str, record: Record<'_>) -> Result<Vec<String>, Unsupported> {
        if let Some(found) = self
            .update_record(device, record)
            .or_else(|| self.connected_record(device, record))
            .or_else(|| self.voted(device, record))
            .or_else(|| self.delivered(record))
            .or_else(|| self.allocated(device, record))
            .or_else(|| self.relocated(device, record))
        {
            return found;
        }
        let world = &self.world;
        let listed = |values: &BTreeMap<String, Vec<String>>| {
            Ok(values.get(device).cloned().unwrap_or_default())
        };
        match record {
            Record::Instructions(subject) if world.order(device, subject).is_some() => Ok(world
                .order(device, subject)
                .map_or_else(Vec::new, |order| order.instructions.clone())),
            Record::Instructions(tab) => work::instructions(world, &self.coordinator, tab),
            Record::Session(tab) => work::session(world, &self.coordinator, tab),
            Record::Focus => work::focus(world, &self.coordinator, device),
            Record::Applied(name) => world.applied(device, name),
            Record::Conflict(name) => world.conflicts(device, name),
            Record::Brief => self.briefed(device),
            Record::Completed => {
                let mut completed = self.completed()?;
                completed.extend(
                    orbist_engine::work::finished_tasks(&self.coordinator).map_err(|_| FAILED)?,
                );
                Ok(completed)
            }
            Record::Evidence(task) => self.evidence(task),
            Record::Cookies(task) => self.browser_record(device, task, true),
            Record::Frames(task) => self.browser_record(device, task, false),
            Record::Running => self.running(device),
            Record::Decisions => {
                orbist_engine::work::spent_decisions(&self.coordinator).map_err(|_| FAILED)
            }
            Record::Recall(name) => self.recalled(name),
            Record::Preferences(name) => self.preferred(name),
            Record::Remaining(account) => self.remaining(account),
            Record::Charges(account) => self.charged(account),
            Record::ChangedFiles => Ok(world.fixes.changed.clone()),
            Record::File(name) if self.source(device, name).is_some() => {
                Ok(self.source(device, name).unwrap_or_default())
            }
            Record::Conversation(task) if world.turns.contains_key(task) => {
                Ok(match self.attached(task)? {
                    Some(Attached::Warm(history)) => history,
                    _ => Vec::new(),
                })
            }
            Record::Recovery(task) if world.turns.contains_key(task) => {
                Ok(match self.attached(task)? {
                    Some(Attached::Gap(gap)) => gap,
                    _ => Vec::new(),
                })
            }
            Record::Inbox(task) => self.inbox(device, task),
            Record::Resumes(task) => self.resumed(task),
            Record::Version => Ok(world.version(device)),
            Record::Blocked(task) => self.blocked(task),
            Record::Notice | Record::Unread => self.noticed(device),
            Record::Grants(subject) if world.order(device, subject).is_some() => Ok(world
                .order(device, subject)
                .map_or_else(Vec::new, |order| order.grants.clone())),
            Record::Launches => Ok(world
                .orders
                .iter()
                .map(|(_, order)| order.attempt.task_id.0.clone())
                .collect()),
            Record::Draft(tab) => work::draft(world, &self.coordinator, tab),
            Record::Tasks(tab) => work::tasks(world, &self.coordinator, tab),
            Record::Conversation(tab) => work::conversation(world, &self.coordinator, tab),
            Record::File(name) => world.checkpoints.file(device, name),
            Record::Staged => world.checkpoints.staged(device),
            Record::Transfer => Ok(world.checkpoints.transfers()),
            Record::Writers => Ok(world.writers(device)),
            Record::PeakWriters => Ok(vec![world.peak_writers.to_string()]),
            Record::Recovery("promotion") => Ok(world.promotion.clone()),
            Record::Recovery(task) => Ok(held_reason(&world.journal(device)?, task)
                .map_err(|_| FAILED)?
                .into_iter()
                .collect()),
            Record::Refusals => listed(&world.refusals),
            Record::Results => listed(&world.results),
            Record::Requests => world.request_texts(device),
            Record::Acknowledged => world.acknowledged(device),
            Record::Replicated => world.replicated(device),
            Record::Grants(approval) => world.grants(device, approval),
            Record::Consumed => world.consumed(device),
            Record::Held => held_effects(world, device),
            Record::Journal(subject) => journal_of(world, device, subject),
            Record::Queue => self.queued_work(device),
            Record::Disclosures => self.disclosures(device),
            Record::Logs => Ok(world.log.clone()),
            Record::Effects => Ok(world.service.effects(device, &world.home)),
            Record::Prompts => Ok(world.prompts.clone()),
            _ => Err(Unsupported("history")),
        }
    }
}

fn granted(
    world: &mut World,
    home: &Coordinator,
    device: &str,
    task: &str,
    effect: &str,
) -> Result<bool, Unsupported> {
    let mut journal = world.journal(&world.home)?;
    match require_grant(&mut journal, home, task, effect) {
        Ok(()) => Ok(true),
        Err(missing @ GrantError::Missing) => {
            world.prompts.push(effect.to_owned());
            world.refuse(device, &missing.to_string())?;
            Ok(false)
        }
        Err(GrantError::Journal(_)) => Err(FAILED),
    }
}

fn held_effects(world: &World, device: &str) -> Result<Vec<String>, Unsupported> {
    let mut held = world.held(device)?;
    let journal = world.journal(&world.home)?;
    held.extend(grant_holds(&journal).map_err(|_| FAILED)?);
    Ok(held)
}

fn completed(world: &World, task: &str, effect: &str) -> Result<(), Unsupported> {
    let mut journal = world.journal(&world.home)?;
    let confirmed = orbist_engine::execution::effect(&journal, effect)
        .map_err(|_| FAILED)?
        .is_some_and(|record| record.result.is_some());
    if confirmed {
        record_done(&mut journal, task, effect).map_err(|_| FAILED)?;
    }
    Ok(())
}

fn journal_of(world: &World, device: &str, subject: &str) -> Result<Vec<String>, Unsupported> {
    let journal = world.journal(&world.home)?;
    let trail = task_trail(&journal, subject).map_err(|_| FAILED)?;
    if trail.is_empty() {
        world.trail(device, subject)
    } else {
        Ok(trail)
    }
}
