use std::time::Duration;

use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_protocol::{
    AttemptState, Message, NodeKey, Progress, Refusal, Timestamp,
    workload::{Batch, EXECUTION, Event, Order, Poll, Profile, Receipt, Started},
};
use orbist_remote::control::{RunLog, RunScope, Status};
use orbist_store::{Change, Scope};
use serde::Deserialize;

use super::{Coordinator, Execution, HEARTBEAT_TIMEOUT, Session};

pub(super) struct WorkerProfile {
    pub(super) profiles: Vec<Profile>,
    pub(super) observed_ms: u64,
    pub(super) capacity: u32,
}

#[derive(Deserialize, PartialEq, Eq)]
struct Pairing {
    pin: String,
    #[serde(default)]
    grant: String,
    node: Option<String>,
}

impl Coordinator {
    pub const CALLER_REVOKED: &'static str = "caller revoked";

    #[must_use]
    pub fn caller_key(task: &str) -> String {
        format!("phone/caller/{task}")
    }

    fn pairing(&self, key: &str) -> Result<Option<Pairing>, Refusal> {
        self.lookup(Scope::Engine, key)
            .map_err(|_| Refusal::StorageUnavailable)?
            .map(|r| Pairing::deserialize(r.value).map_err(|_| Refusal::StorageUnavailable))
            .transpose()
    }

    pub fn check_caller(&self, task: &str) -> Result<(), Refusal> {
        self.generation()?;
        let Some(caller) = self.pairing(&Self::caller_key(task))? else {
            return Ok(());
        };
        if self.pairing(&format!("phone/device/{}", caller.pin))? == Some(caller) {
            Ok(())
        } else {
            Err(Refusal::Revoked)
        }
    }

    pub fn replace_phone(&mut self, pin: &str, changes: &[Change]) -> Result<(), Refusal> {
        self.generation()?;
        self.withdraw_orders(None, changes, |home, task| {
            Ok(home
                .pairing(&Self::caller_key(task))?
                .is_some_and(|caller| caller.pin == pin))
        })
    }

    fn withdraw_orders(
        &mut self,
        node: Option<&NodeKey>,
        changes: &[Change],
        revoked: impl Fn(&Self, &str) -> Result<bool, Refusal>,
    ) -> Result<(), Refusal> {
        let mut withdrawn = Vec::new();
        for (id, held) in &self.assignments {
            if held.state.is_final()
                || node.is_some_and(|node| node != &held.node)
                || held
                    .execution
                    .as_ref()
                    .is_none_or(|exec| held.offered && exec.stop_requested)
                || !revoked(self, &id.task_id.0)?
            {
                continue;
            }
            let mut updated = held.clone();
            if held.offered {
                if let Some(exec) = updated.execution.as_mut() {
                    exec.stop_requested = true;
                }
            } else {
                updated.state = AttemptState::Failed {
                    reason: Self::CALLER_REVOKED.into(),
                };
            }
            withdrawn.push((id.clone(), updated));
        }
        self.put_assignments(withdrawn, changes)
    }

    #[must_use]
    pub fn authority_generation(&self) -> Option<u64> {
        self.generation().ok()
    }

    pub fn worker_profiles(&self) -> impl Iterator<Item = (&NodeKey, &[Profile], u64, u32)> {
        self.profiles.iter().filter_map(|(node, observed)| {
            self.eligible_worker(node).ok()?;
            Some((
                node,
                observed.profiles.as_slice(),
                observed.observed_ms,
                observed.capacity,
            ))
        })
    }

    pub fn dispatch_order(&mut self, order: Order, extra: &[Change]) -> Result<(), Refusal> {
        self.check_caller(&order.attempt.task_id.0)?;
        if !valid_order_scope(&order) {
            return Err(Refusal::OutOfScope);
        }
        self.eligible_worker(&order.worker)?;
        if let Some(existing) = self.assignments.get(&order.attempt) {
            let same = existing.node == order.worker
                && existing
                    .execution
                    .as_deref()
                    .is_some_and(|exec| exec.order == order);
            if same {
                return self.put_assignments(Vec::new(), extra);
            }
            return Err(Refusal::AttemptAlreadyAssigned);
        }
        let observed = self
            .profiles
            .get(&order.worker)
            .ok_or(Refusal::OutOfScope)?;
        if !self.is_profile_fresh(observed.observed_ms) {
            return Err(Refusal::OutOfScope);
        }
        if !observed
            .profiles
            .iter()
            .any(|candidate| profile_matches(candidate, &order.profile))
        {
            return Err(Refusal::OutOfScope);
        }
        let pending = self.pending_executions(&order.worker);
        if pending >= usize::try_from(observed.capacity).unwrap_or(usize::MAX) {
            return Err(Refusal::OutOfScope);
        }
        let attempt = order.attempt.clone();
        let node = order.worker.clone();
        let assignment = super::Assignment {
            execution: Some(Box::new(Execution {
                order,
                events: Vec::new(),
                stop_requested: false,
                parent_notified: false,
            })),
            node,
            state: AttemptState::Pending,
            progress: None,
            offered: false,
        };
        self.put_assignments(vec![(attempt, assignment)], extra)
    }

    pub fn stop_order(&mut self, attempt: &AttemptRef) -> Result<(), Refusal> {
        self.generation()?;
        let current = self.assignments.get(attempt).ok_or(Refusal::OutOfScope)?;
        let exec = current.execution.as_deref().ok_or(Refusal::OutOfScope)?;
        if exec.stop_requested || current.state.is_final() {
            return Ok(());
        }
        let mut updated = current.clone();
        if let Some(exec) = updated.execution.as_deref_mut() {
            exec.stop_requested = true;
        }
        self.put_assignments(vec![(attempt.clone(), updated)], &[])
    }

    pub fn notify_parent(
        &mut self,
        attempt: &AttemptRef,
        extra: &[Change],
    ) -> Result<bool, Refusal> {
        self.settle_attempt(attempt, extra, false)
    }

    pub fn settle_revoked(
        &mut self,
        attempt: &AttemptRef,
        local: &[Change],
    ) -> Result<bool, Refusal> {
        self.settle_attempt(attempt, local, true)
    }

    fn settle_attempt(
        &mut self,
        attempt: &AttemptRef,
        extra: &[Change],
        revoked: bool,
    ) -> Result<bool, Refusal> {
        self.generation()?;
        let current = self.assignments.get(attempt).ok_or(Refusal::OutOfScope)?;
        let exec = current.execution.as_deref().ok_or(Refusal::OutOfScope)?;
        if !current.state.is_final() || exec.parent_notified {
            return Ok(false);
        }
        match self.check_caller(&attempt.task_id.0) {
            Err(Refusal::Revoked) if revoked => {}
            Ok(()) if revoked => return Err(Refusal::OutOfScope),
            other => other?,
        }
        let mut updated = current.clone();
        if revoked {
            updated.state = AttemptState::Failed {
                reason: Self::CALLER_REVOKED.into(),
            };
        }
        if let Some(exec) = updated.execution.as_deref_mut() {
            exec.parent_notified = true;
        }
        self.put_assignments(vec![(attempt.clone(), updated)], extra)?;
        Ok(true)
    }

    pub(super) fn work_poll(
        &mut self,
        session: &Session,
        poll: Poll,
        now: Timestamp,
    ) -> Result<Message, Refusal> {
        let generation = self.generation()?;
        self.check_session(session)?;
        let node = session.peer.node_key.clone();
        self.eligible_worker(&node)?;
        if !session.capabilities.contains(EXECUTION) {
            return Err(Refusal::OutOfScope);
        }
        if poll.generation != generation {
            return Err(Refusal::StaleGeneration);
        }
        if let Some(member) = self.members.get_mut(&node) {
            member.last_seen = now;
            member.free_slots = poll.capacity;
        }
        self.profiles.insert(
            node.clone(),
            WorkerProfile {
                profiles: poll.profiles,
                observed_ms: now.0,
                capacity: poll.capacity,
            },
        );
        self.withdraw_orders(Some(&node), &[], |home, task| {
            match home.check_caller(task) {
                Ok(()) => Ok(false),
                Err(Refusal::Revoked) => Ok(true),
                Err(error) => Err(error),
            }
        })?;
        let receipt = match poll.event {
            Some(event) => Some(self.record_event(&node, event)?),
            None => None,
        };
        let transfer = crate::transfer::exchange(self, &node, poll.transfer.as_ref())?;
        let stops = self.stop_requests_for(&node);
        let order = self.next_order_for(&node)?;
        Ok(Message::WorkBatch(Box::new(Batch {
            generation,
            receipt,
            order,
            stops,
            transfer,
        })))
    }

    fn eligible_worker(&self, node: &NodeKey) -> Result<(), Refusal> {
        let member = self.members.get(node).ok_or(Refusal::NotEnrolled)?;
        if member.revoked {
            return Err(Refusal::Revoked);
        }
        if !member.role.runs_work() || !member.capabilities.contains(EXECUTION) {
            return Err(Refusal::OutOfScope);
        }
        Ok(())
    }

    fn is_profile_fresh(&self, observed_ms: u64) -> bool {
        self.clock
            .0
            .checked_sub(observed_ms)
            .is_some_and(|age| Duration::from_millis(age) <= HEARTBEAT_TIMEOUT)
    }

    fn pending_executions(&self, node: &NodeKey) -> usize {
        self.assignments
            .values()
            .filter(|assignment| {
                assignment.node == *node
                    && assignment.state == AttemptState::Pending
                    && assignment
                        .execution
                        .as_deref()
                        .is_some_and(|exec| !exec.stop_requested)
            })
            .count()
    }

    fn record_event(&mut self, node: &NodeKey, event: Event) -> Result<Receipt, Refusal> {
        let attempt = AttemptRef {
            task_id: TaskId(event.report.scope.task.clone()),
            attempt_id: AttemptId(event.report.scope.run.clone()),
        };
        let current = self.assignments.get(&attempt).ok_or(Refusal::OutOfScope)?;
        if current.node != *node {
            return Err(Refusal::OutOfScope);
        }
        let exec = current.execution.as_deref().ok_or(Refusal::OutOfScope)?;
        let expected_scope = RunScope {
            origin: exec.order.origin.clone(),
            task: attempt.task_id.0.clone(),
            run: attempt.attempt_id.0.clone(),
            worker: node.0.clone(),
        };
        let mut log = RunLog::new(expected_scope);
        for prior in &exec.events {
            log.receive(prior.report.clone())
                .map_err(|_| Refusal::StorageUnavailable)?;
        }
        let is_new = log
            .receive(event.report.clone())
            .map_err(|_| Refusal::OutOfScope)?;
        let sequence = event.report.sequence;
        if !is_new {
            let index =
                usize::try_from(sequence.saturating_sub(1)).map_err(|_| Refusal::OutOfScope)?;
            if exec.events.get(index) == Some(&event) {
                return Ok(Receipt { attempt, sequence });
            }
            return Err(Refusal::OutOfScope);
        }
        if current.state.is_final() {
            return Err(Refusal::OutOfScope);
        }
        let next_state = validate_event(exec, &event)?;
        let mut updated = current.clone();
        updated.offered = true;
        updated.state = next_state;
        if event.report.status == Status::Progress {
            updated.progress = Some(Progress {
                stage: "running".to_owned(),
                text: event.report.summary.clone(),
                steps: None,
            });
        }
        if let Some(updated_exec) = updated.execution.as_deref_mut() {
            updated_exec.events.push(event);
        }
        self.put_assignments(vec![(attempt.clone(), updated)], &[])?;
        Ok(Receipt { attempt, sequence })
    }

    fn stop_requests_for(&self, node: &NodeKey) -> Vec<AttemptRef> {
        self.assignments
            .iter()
            .filter(|(_, assignment)| {
                assignment.node == *node
                    && !assignment.state.is_final()
                    && assignment
                        .execution
                        .as_deref()
                        .is_some_and(|exec| exec.stop_requested)
            })
            .map(|(attempt, _)| attempt.clone())
            .collect()
    }

    fn next_order_for(&mut self, node: &NodeKey) -> Result<Option<Order>, Refusal> {
        if self.awaits_update(node) {
            return Ok(None);
        }
        let chosen = self.assignments.iter().find_map(|(attempt, assignment)| {
            let exec = assignment.execution.as_deref()?;
            if assignment.node == *node
                && assignment.state == AttemptState::Pending
                && !exec.stop_requested
                && exec.events.is_empty()
            {
                Some((attempt.clone(), exec.order.clone()))
            } else {
                None
            }
        });
        let Some((attempt, order)) = chosen else {
            return Ok(None);
        };
        self.mark_offered(&attempt)?;
        Ok(Some(order))
    }
}

fn valid_order_scope(order: &Order) -> bool {
    [
        order.origin.as_str(),
        order.attempt.task_id.0.as_str(),
        order.attempt.attempt_id.0.as_str(),
        order.worker.0.as_str(),
    ]
    .into_iter()
    .all(|value| !value.trim().is_empty())
}

fn profile_matches(reported: &Profile, requested: &Profile) -> bool {
    reported.project == requested.project
        && reported.repository == requested.repository
        && reported.revision == requested.revision
        && reported.driver == requested.driver
        && reported.account == requested.account
        && requested
            .grants
            .iter()
            .all(|grant| reported.grants.contains(grant))
}

fn valid_stamp(order: &Order, stamp: &Started) -> bool {
    !stamp.machine.trim().is_empty()
        && stamp.driver == order.profile.driver
        && stamp.revision == order.profile.revision
        && !stamp.workspace.trim().is_empty()
        && stamp.pid != 0
}

fn validate_event(exec: &Execution, event: &Event) -> Result<AttemptState, Refusal> {
    let has_started = exec
        .events
        .iter()
        .any(|prior| prior.report.status == Status::Started);
    match event.report.status {
        Status::Started => {
            let stamp = event.started.as_ref().ok_or(Refusal::OutOfScope)?;
            if !exec.events.is_empty() || !valid_stamp(&exec.order, stamp) {
                return Err(Refusal::OutOfScope);
            }
            Ok(AttemptState::Running)
        }
        Status::PreparationFailed { .. } => {
            if !exec.events.is_empty() || event.started.is_some() {
                return Err(Refusal::OutOfScope);
            }
            Ok(AttemptState::Failed {
                reason: event.report.summary.clone(),
            })
        }
        Status::Progress => {
            if !has_started || event.started.is_some() {
                return Err(Refusal::OutOfScope);
            }
            Ok(AttemptState::Running)
        }
        Status::Completed => {
            if !has_started || event.started.is_some() {
                return Err(Refusal::OutOfScope);
            }
            Ok(AttemptState::Completed {
                output: event.report.summary.clone(),
            })
        }
        Status::Failed | Status::Blocked => {
            if event.started.is_some() {
                return Err(Refusal::OutOfScope);
            }
            Ok(AttemptState::Failed {
                reason: event.report.summary.clone(),
            })
        }
        Status::Cancelled => {
            if !exec.stop_requested || event.started.is_some() {
                return Err(Refusal::OutOfScope);
            }
            let reason = if event.report.summary.trim().is_empty() {
                "cancelled".to_owned()
            } else {
                event.report.summary.clone()
            };
            Ok(AttemptState::Failed { reason })
        }
    }
}
