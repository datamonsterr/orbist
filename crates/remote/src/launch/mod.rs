use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

pub const LEASE_MS: u64 = 5 * 60 * 1000;
pub const FUTURE_MS: u64 = 10 * 60 * 1000;
pub const ADMIT_WINDOW_MS: u64 = 25 * 24 * 60 * 60 * 1000;
pub const PLACER_BOUND: usize = 4096;
pub const DEFAULT_PENDING_LIMIT: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacementKey {
    pub owner_key: String,
    pub attempt: u64,
    pub issued_at_ms: u64,
    pub fence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dispatch {
    pub key: PlacementKey,
    pub target: String,
    pub payload_json: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FencedRefusal {
    Full,
    Cordoned,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Started {
        thread_id: String,
        run_id: String,
    },
    NotStarted {
        reason: String,
        refused: Option<FencedRefusal>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmitRefusal {
    Expired,
    Future,
    PlacerBound,
    WrongWorker,
    StaleCoordinator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetAnswer {
    Settled(Outcome),
    Refused(AdmitRefusal),
    Conflicting,
    Pending,
    StoreUnavailable,
    NoAnswer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedAttempt {
    dispatch: Dispatch,
    outcome: Option<Outcome>,
}

impl RecordedAttempt {
    #[must_use]
    pub fn new(dispatch: Dispatch) -> Self {
        orbist_trace::skip!(
            "RecordedAttempt::new only constructs a launch admission record value with no transition to record"
        );
        Self {
            dispatch,
            outcome: None,
        }
    }

    pub fn settle(&mut self, sent: &Dispatch, answer: TargetAnswer) -> bool {
        orbist_trace::skip!(
            "RecordedAttempt::settle is an internal helper of the launch admission record with no externally visible transition of its own"
        );
        if self.outcome.is_some() || sent != &self.dispatch {
            return false;
        }
        match answer {
            TargetAnswer::Settled(outcome) => {
                self.outcome = Some(outcome);
                true
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoverStep<'a> {
    NotSent,
    Done(&'a Outcome),
    Send(&'a Dispatch),
}

#[must_use]
pub fn recover(latest: Option<&RecordedAttempt>) -> RecoverStep<'_> {
    orbist_trace::skip!(
        "recover is a deterministic or low-level step of the launch admission record and its owning caller records the resulting state change"
    );
    let Some(a) = latest else {
        return RecoverStep::NotSent;
    };
    match &a.outcome {
        Some(outcome) => RecoverStep::Done(outcome),
        None => RecoverStep::Send(&a.dispatch),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Reservation {
    key: PlacementKey,
    placer: String,
    #[serde(flatten)]
    decision: Decision,
    lease_until_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    digest: [u8; 32],
    outcome: Option<Outcome>,
}

impl Decision {
    #[must_use]
    pub fn answer(&self, digest: &[u8; 32]) -> TargetAnswer {
        orbist_trace::skip!(
            "Decision::answer is an internal helper of the launch admission record with no externally visible transition of its own"
        );
        if self.digest != *digest {
            return TargetAnswer::Conflicting;
        }
        self.outcome
            .clone()
            .map_or(TargetAnswer::Pending, TargetAnswer::Settled)
    }

    pub fn finish(&mut self, digest: &[u8; 32], outcome: Outcome) -> bool {
        orbist_trace::skip!(
            "Decision::finish is a deterministic or low-level step of the launch admission record and its owning caller records the resulting state change"
        );
        if self.outcome.is_some() || self.digest != *digest {
            return false;
        }
        self.outcome = Some(outcome);
        true
    }

    fn new(digest: [u8; 32], pending: usize, ctx: &AdmitContext) -> Self {
        orbist_trace::skip!(
            "Decision::new only constructs a launch admission record value with no transition to record"
        );
        let full = match ctx.max_threads {
            None => pending >= DEFAULT_PENDING_LIMIT,
            Some(max) => pending.saturating_add(ctx.live) >= max as usize,
        };
        let refused = if ctx.cordoned {
            Some(FencedRefusal::Cordoned)
        } else if full {
            Some(FencedRefusal::Full)
        } else {
            None
        };
        let outcome = refused.map(|reason| Outcome::NotStarted {
            reason: match reason {
                FencedRefusal::Full => "placement_full",
                FencedRefusal::Cordoned => "placement_cordoned",
            }
            .into(),
            refused: Some(reason),
        });
        Self { digest, outcome }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmitContext {
    pub now_ms: u64,
    pub cordoned: bool,
    pub live: usize,
    pub max_threads: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitDecision {
    Admitted,
    Answer(TargetAnswer),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Worker {
    target: String,
    coordinator: String,
    term: u64,
    watermark_ms: u64,
    rows: Vec<Reservation>,
}

impl Worker {
    #[must_use]
    pub fn new(target: String, coordinator: String, term: u64) -> Self {
        orbist_trace::skip!(
            "Worker::new only constructs a launch admission record value with no transition to record"
        );
        Self {
            target,
            coordinator,
            term,
            watermark_ms: 0,
            rows: Vec::new(),
        }
    }

    pub fn handoff(&mut self, coordinator: String, term: u64) -> bool {
        orbist_trace::event!("remote.launch.coordinator_handoff", "term": term);
        if term <= self.term {
            return false;
        }
        self.coordinator = coordinator;
        self.term = term;
        true
    }

    pub fn prune(&mut self, through_ms: u64) {
        orbist_trace::skip!(
            "Worker::prune is a deterministic or low-level step of the launch admission record and its owning caller records the resulting state change"
        );
        self.watermark_ms = self.watermark_ms.max(through_ms);
        self.rows.retain(|row| {
            row.decision.outcome.is_none() || row.key.issued_at_ms > self.watermark_ms
        });
    }

    pub fn authorize(&self, placer: &str, term: u64, target: &str) -> Result<(), AdmitRefusal> {
        orbist_trace::event!("remote.launch.authorize", "term": term);
        if term != self.term || placer != self.coordinator {
            return Err(AdmitRefusal::StaleCoordinator);
        }
        if target != self.target {
            return Err(AdmitRefusal::WrongWorker);
        }
        Ok(())
    }

    pub fn reserve(
        &self,
        placer: &str,
        term: u64,
        target: &str,
        digest: [u8; 32],
        existing: Option<&Decision>,
        load: impl FnOnce() -> (usize, AdmitContext),
    ) -> Result<Decision, TargetAnswer> {
        orbist_trace::skip!(
            "Worker::reserve is a deterministic or low-level step of the launch admission record and its owning caller records the resulting state change"
        );
        self.authorize(placer, term, target)
            .map_err(TargetAnswer::Refused)?;
        if let Some(row) = existing {
            return Err(row.answer(&digest));
        }
        let (pending, ctx) = load();
        Ok(Decision::new(digest, pending, &ctx))
    }

    pub fn admit(
        &mut self,
        placer: &str,
        term: u64,
        send: &Dispatch,
        ctx: &AdmitContext,
    ) -> AdmitDecision {
        use AdmitDecision::{Admitted, Answer};
        orbist_trace::event!("remote.launch.admit", "term": term);
        if let Err(reason) = self.authorize(placer, term, &send.target) {
            return Answer(TargetAnswer::Refused(reason));
        }
        let key = &send.key;
        let hash = dispatch_digest(send);
        if let Some(row) = self.rows.iter().find(|row| &row.key == key) {
            return Answer(row.decision.answer(&hash));
        }
        let refuse = |reason| Answer(TargetAnswer::Refused(reason));
        if key.issued_at_ms <= self.watermark_ms {
            return refuse(AdmitRefusal::Expired);
        }
        if key.issued_at_ms > ctx.now_ms.saturating_add(FUTURE_MS) {
            return refuse(AdmitRefusal::Future);
        }
        if key.issued_at_ms < ctx.now_ms.saturating_sub(ADMIT_WINDOW_MS) {
            return refuse(AdmitRefusal::Expired);
        }
        if self.rows.iter().filter(|row| row.placer == placer).count() >= PLACER_BOUND {
            return refuse(AdmitRefusal::PlacerBound);
        }
        let pending = self
            .rows
            .iter()
            .filter(|row| row.decision.outcome.is_none())
            .count();
        let decision = Decision::new(hash, pending, ctx);
        let result = decision
            .outcome
            .clone()
            .map_or(Admitted, |o| Answer(TargetAnswer::Settled(o)));
        self.rows.push(Reservation {
            key: key.clone(),
            placer: placer.to_owned(),
            lease_until_ms: ctx.now_ms.saturating_add(LEASE_MS),
            decision,
        });
        result
    }

    pub fn finish(&mut self, send: &Dispatch, outcome: Outcome) -> bool {
        orbist_trace::skip!(
            "Worker::finish is a deterministic or low-level step of the launch admission record and its owning caller records the resulting state change"
        );
        let Some(row) = self.rows.iter_mut().find(|r| r.key == send.key) else {
            return false;
        };
        self.target == send.target && row.decision.finish(&dispatch_digest(send), outcome)
    }
}

fn dispatch_digest(send: &Dispatch) -> [u8; 32] {
    orbist_trace::skip!(
        "dispatch_digest handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    let mut hash = [0; 32];
    hash.copy_from_slice(digest(&SHA256, send.payload_json.as_bytes()).as_ref());
    hash
}

#[cfg(test)]
mod tests;
