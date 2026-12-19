use orbist_domain::tasks::AttemptRef;
use orbist_protocol::{AttemptState, Message, NodeKey, Refusal};
use orbist_remote::launch::{
    AdmitContext, AdmitDecision, AdmitRefusal, Decision, Outcome, TargetAnswer, Worker,
};
use sha2::{Digest, Sha256};

use super::{Device, Launch, LedgerEntry};
use crate::{
    ReplicaError, SessionError,
    delivery::{on_offer, on_withdrawal},
};

impl Device {
    pub(super) fn authenticate(
        &mut self,
        home: &NodeKey,
        local: &NodeKey,
        generation: u64,
    ) -> Result<(), SessionError> {
        orbist_trace::event!("device.authenticated", "generation": generation);
        let Some(worker) = &mut self.worker else {
            self.worker = Some(Worker::new(local.0.clone(), home.0.clone(), generation));
            return Ok(());
        };
        let mut current = worker.clone();
        if generation > self.generation {
            current.handoff(home.0.clone(), generation);
        }
        current
            .authorize(&home.0, generation, &local.0)
            .map_err(|reason| SessionError::Refused {
                reason: if reason == AdmitRefusal::WrongWorker {
                    Refusal::OutOfScope
                } else {
                    Refusal::StaleGeneration
                },
                detail: None,
            })?;
        *worker = current;
        Ok(())
    }

    #[must_use]
    pub fn authenticated_generation(&self) -> Option<u64> {
        orbist_trace::skip!("Read-only authenticated generation accessor");
        self.session.as_ref().map(|_| self.generation)
    }

    pub fn set_draining(&mut self, draining: bool) -> Result<(), ReplicaError> {
        orbist_trace::event!("device.draining_set", "draining": draining);
        self.note("drain", &LedgerEntry::Drain(draining))?;
        self.draining = draining;
        Ok(())
    }

    fn load(&self) -> (usize, usize) {
        orbist_trace::skip!("Pure load count over attempts");
        let mut pending = 0;
        let mut live = 0;
        for state in self.attempts.values() {
            match state {
                AttemptState::Pending => pending += 1,
                AttemptState::Running => live += 1,
                _ => {}
            }
        }
        (pending, live)
    }

    pub(super) fn available_slots(&self) -> u32 {
        orbist_trace::skip!("Pure available slot computation");
        if self.draining {
            return 0;
        }
        let (pending, live) = self.load();
        self.capacity
            .unwrap_or(1)
            .saturating_sub(u32::try_from(pending + live).unwrap_or(u32::MAX))
    }

    fn reserve(
        &self,
        home: &NodeKey,
        target: &NodeKey,
        digest: [u8; 32],
        existing: Option<&Decision>,
        capacity: Option<u32>,
    ) -> Result<Decision, TargetAnswer> {
        orbist_trace::skip!("Pure reservation attempt; admit_order records the decision");
        let worker = self
            .worker
            .as_ref()
            .filter(|_| self.role.runs_work())
            .ok_or(TargetAnswer::Refused(AdmitRefusal::WrongWorker))?;
        worker.reserve(
            &home.0,
            self.generation,
            &target.0,
            digest,
            existing,
            || {
                let (pending, live) = self.load();
                (
                    pending,
                    AdmitContext {
                        now_ms: 0,
                        cordoned: self.draining,
                        live,
                        max_threads: capacity,
                    },
                )
            },
        )
    }

    pub fn admit_order(
        &mut self,
        attempt: &AttemptRef,
        target: &NodeKey,
        digest: [u8; 32],
    ) -> Result<AdmitDecision, SessionError> {
        orbist_trace::event!("device.order_admission", "task": attempt.task_id.0, "attempt": attempt.attempt_id.0);
        let home = self.session.as_ref().ok_or(SessionError::Refused {
            reason: Refusal::Unauthenticated,
            detail: None,
        })?;
        let existing = self.launches.get(attempt).map(|launch| &launch.decision);
        let decision = match self.reserve(
            home,
            target,
            digest,
            existing,
            Some(self.capacity.unwrap_or(1)),
        ) {
            Err(answer) => return Ok(AdmitDecision::Answer(answer)),
            Ok(_) if self.attempts.contains_key(attempt) => {
                return Ok(AdmitDecision::Answer(TargetAnswer::Conflicting));
            }
            Ok(row) => row,
        };
        let answer = decision.answer(&digest);
        let (state, answer) = match &answer {
            TargetAnswer::Settled(Outcome::NotStarted { reason, .. }) => (
                AttemptState::Failed {
                    reason: reason.clone(),
                },
                AdmitDecision::Answer(answer),
            ),
            TargetAnswer::Pending => (AttemptState::Pending, AdmitDecision::Admitted),
            _ => return Ok(AdmitDecision::Answer(answer)),
        };
        self.note_attempt(
            attempt,
            state,
            Some(Launch {
                decision,
                withdrawn: false,
            }),
        )?;
        Ok(answer)
    }

    pub fn mark_started(
        &mut self,
        attempt: &AttemptRef,
        digest: [u8; 32],
        thread_id: String,
        run_id: String,
    ) -> Result<bool, ReplicaError> {
        orbist_trace::event!("device.attempt_started", "task": attempt.task_id.0, "attempt": attempt.attempt_id.0);
        let Some(mut launch) = self.launches.get(attempt).cloned() else {
            return Ok(false);
        };
        if thread_id.is_empty()
            || run_id.is_empty()
            || !launch
                .decision
                .finish(&digest, Outcome::Started { thread_id, run_id })
        {
            return Ok(false);
        }
        self.note_attempt(attempt, AttemptState::Running, Some(launch))?;
        self.executions += 1;
        Ok(true)
    }

    pub fn finish_order(
        &mut self,
        attempt: &AttemptRef,
        digest: [u8; 32],
        state: AttemptState,
    ) -> Result<bool, ReplicaError> {
        orbist_trace::event!("device.attempt_finished", "task": attempt.task_id.0, "attempt": attempt.attempt_id.0);
        let Some(mut launch) = self.launches.get(attempt).cloned() else {
            return Ok(false);
        };
        match (self.attempt(attempt), &state) {
            (Some(AttemptState::Pending), AttemptState::Failed { reason }) => {
                if !launch.decision.finish(
                    &digest,
                    Outcome::NotStarted {
                        reason: reason.clone(),
                        refused: None,
                    },
                ) {
                    return Ok(false);
                }
            }
            (Some(AttemptState::Running), _)
                if state.is_final()
                    && matches!(
                        launch.decision.answer(&digest),
                        TargetAnswer::Settled(Outcome::Started { .. })
                    ) => {}
            _ => return Ok(false),
        }
        self.note_attempt(attempt, state, Some(launch))?;
        Ok(true)
    }

    #[must_use]
    pub fn withdrawal_requested(&self, attempt: &AttemptRef) -> bool {
        orbist_trace::skip!("Read-only withdrawal flag lookup");
        self.launches
            .get(attempt)
            .is_some_and(|launch| launch.withdrawn)
    }

    pub(super) fn start(
        &mut self,
        attempt: AttemptRef,
        home: &NodeKey,
        local: &NodeKey,
    ) -> Result<Message, SessionError> {
        orbist_trace::event!("device.order_offered", "task": attempt.task_id.0, "attempt": attempt.attempt_id.0);
        if !self.role.runs_work() {
            return Err(SessionError::Refused {
                reason: Refusal::OutOfScope,
                detail: None,
            });
        }
        if self.launches.contains_key(&attempt) {
            return Err(SessionError::Refused {
                reason: Refusal::AttemptAlreadyAssigned,
                detail: None,
            });
        }
        let accepted = if let Some(state) = on_offer(self.attempt(&attempt)) {
            let digest =
                Sha256::digest(serde_json::to_vec(&attempt).map_err(ReplicaError::from)?).into();
            let row = self
                .reserve(home, local, digest, None, self.capacity)
                .map_err(|_| SessionError::Refused {
                    reason: Refusal::OutOfScope,
                    detail: None,
                })?;
            if let TargetAnswer::Settled(Outcome::NotStarted { reason, .. }) = row.answer(&digest) {
                self.note_attempt(&attempt, AttemptState::Failed { reason }, None)?;
                false
            } else {
                self.note_attempt(&attempt, state, None)?;
                self.executions += 1;
                true
            }
        } else {
            !matches!(self.attempt(&attempt), Some(AttemptState::Failed { .. }))
        };
        Ok(Message::AssignmentAck { attempt, accepted })
    }

    pub(super) fn withdraw(&mut self, attempt: AttemptRef) -> Result<Message, ReplicaError> {
        orbist_trace::event!("device.order_withdrawn", "task": attempt.task_id.0, "attempt": attempt.attempt_id.0);
        if let Some(mut launch) = self.launches.get(&attempt).cloned() {
            if let Some(state) = self.attempt(&attempt).filter(|state| !state.is_final()) {
                launch.withdrawn = true;
                self.note_attempt(&attempt, state.clone(), Some(launch))?;
            }
            return Ok(self.report(vec![attempt]));
        }
        if let Some(state) = on_withdrawal(self.attempt(&attempt)) {
            self.note_attempt(&attempt, state, None)?;
        }
        Ok(Message::AssignmentAck {
            attempt,
            accepted: false,
        })
    }
}
