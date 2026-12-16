use std::{
    collections::VecDeque,
    hash::{BuildHasher, Hasher, RandomState},
    time::Duration,
};

use super::{established_reconnect_delay, retry_delay};

pub const BURST_PAUSE_MAX: Duration = Duration::from_secs(30);
pub const STABLE_RUN: Duration = Duration::from_secs(60);

pub const REOPEN_FIRST: Duration = Duration::from_millis(250);
pub const REOPEN_MAX: Duration = Duration::from_secs(4);
pub const REOPEN_QUIET: Duration = Duration::from_secs(30);
pub const REOPEN_WINDOW: Duration = Duration::from_secs(60);
pub const REOPEN_BURST: usize = 8;

pub const CONNECTION_PROBE_TIMEOUT: Duration = Duration::from_secs(15);
pub const QUICK_CONNECTION_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
pub const LONG_RESUME_PROBE_TIMEOUT: Duration = Duration::from_millis(1_500);
pub const LONG_RESUME_REMOTE_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
pub const CLOCK_JUMP_THRESHOLD: Duration = Duration::from_secs(5);

#[must_use]
pub fn jitter_sample() -> f64 {
    orbist_trace::skip!(
        "jitter_sample is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    let bits = RandomState::new().build_hasher().finish() >> 11;
    #[allow(clippy::cast_precision_loss)]
    let fraction = (bits as f64) / ((1_u64 << 53) as f64);
    fraction.clamp(0.0, 1.0)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reopens {
    wait: Duration,
    last_reopen_mono_ms: Option<u64>,
    recent_reopens_mono_ms: VecDeque<u64>,
}

impl Reopens {
    fn prune(&mut self, now_ms: u64) {
        orbist_trace::skip!(
            "Reopens::prune is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
        );
        let window_ms = u64::try_from(REOPEN_WINDOW.as_millis()).unwrap_or(u64::MAX);
        while self
            .recent_reopens_mono_ms
            .front()
            .is_some_and(|&t| now_ms.saturating_sub(t) > window_ms)
        {
            self.recent_reopens_mono_ms.pop_front();
        }
    }

    pub fn has_budget(&mut self, now_ms: u64) -> bool {
        orbist_trace::skip!(
            "Reopens::has_budget is a read-only or arithmetic helper for the path scheduling; its caller records any transition"
        );
        self.prune(now_ms);
        self.recent_reopens_mono_ms.len() < REOPEN_BURST
    }

    pub fn next(&mut self, now_ms: u64) -> Option<Duration> {
        orbist_trace::skip!(
            "Reopens::next is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
        );
        let quiet_ms = u64::try_from(REOPEN_QUIET.as_millis()).unwrap_or(u64::MAX);
        if !self.has_budget(now_ms) {
            return None;
        }
        self.recent_reopens_mono_ms.push_back(now_ms);
        self.wait = match self.last_reopen_mono_ms {
            Some(last) if now_ms.saturating_sub(last) < quiet_ms => {
                self.wait.saturating_mul(2).clamp(REOPEN_FIRST, REOPEN_MAX)
            }
            _ => REOPEN_FIRST,
        };
        self.last_reopen_mono_ms = Some(now_ms);
        Some(self.wait)
    }

    pub fn reset(&mut self) {
        orbist_trace::skip!(
            "Reopens::reset is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
        );
        self.wait = Duration::ZERO;
        self.last_reopen_mono_ms = None;
        self.recent_reopens_mono_ms.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeReason {
    ApplicationActive,
    SleepResume,
    LongResume,
    ClockJump,
    NetworkChanged,
    ApplicationFocused,
    CredentialsChanged,
}

#[must_use]
pub const fn resets_retry_backoff(reason: WakeReason) -> bool {
    orbist_trace::skip!(
        "resets_retry_backoff is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    matches!(
        reason,
        WakeReason::ApplicationActive
            | WakeReason::SleepResume
            | WakeReason::LongResume
            | WakeReason::ClockJump
            | WakeReason::NetworkChanged
    )
}

#[must_use]
pub const fn reaches_retry_owner(reason: WakeReason) -> bool {
    orbist_trace::skip!(
        "reaches_retry_owner is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    !matches!(reason, WakeReason::ApplicationFocused)
}

#[must_use]
pub const fn probe_timeout(reason: WakeReason, fast_route: bool) -> Option<Duration> {
    orbist_trace::skip!(
        "probe_timeout is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    match reason {
        WakeReason::ApplicationActive => Some(CONNECTION_PROBE_TIMEOUT),
        WakeReason::LongResume => {
            if fast_route {
                Some(LONG_RESUME_PROBE_TIMEOUT)
            } else {
                Some(LONG_RESUME_REMOTE_PROBE_TIMEOUT)
            }
        }
        WakeReason::SleepResume | WakeReason::ClockJump | WakeReason::NetworkChanged => {
            if fast_route {
                Some(QUICK_CONNECTION_PROBE_TIMEOUT)
            } else {
                Some(CONNECTION_PROBE_TIMEOUT)
            }
        }
        WakeReason::ApplicationFocused | WakeReason::CredentialsChanged => None,
    }
}

#[must_use]
pub fn detect_clock_jump(
    previous_wall_ms: u64,
    current_wall_ms: u64,
    elapsed_monotonic: Duration,
    threshold: Duration,
) -> Option<WakeReason> {
    orbist_trace::skip!(
        "detect_clock_jump is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    let threshold_ms = i128::from(u64::try_from(threshold.as_millis()).unwrap_or(u64::MAX));
    let mono_ms = i128::from(u64::try_from(elapsed_monotonic.as_millis()).unwrap_or(u64::MAX));
    let wall_delta_ms = i128::from(current_wall_ms) - i128::from(previous_wall_ms);
    let drift_ms = wall_delta_ms - mono_ms;
    if drift_ms.abs() < threshold_ms {
        return None;
    }
    if drift_ms < 0 {
        return Some(WakeReason::ClockJump);
    }
    let long_resume_ms = i128::from(u64::try_from(STABLE_RUN.as_millis()).unwrap_or(u64::MAX));
    if drift_ms >= long_resume_ms {
        Some(WakeReason::LongResume)
    } else {
        Some(WakeReason::SleepResume)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryDecision {
    pub delay: Duration,
    pub burst_capped: bool,
    pub was_stable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeAction {
    Ignore,
    ProbePath { timeout: Duration },
    RetryNow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    Alive,
    Dead,
    Inconclusive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeAction {
    KeepPath,
    ReplacePath(RetryDecision),
}

fn jitter_between(min: Duration, max: Duration, random: f64) -> Duration {
    orbist_trace::skip!(
        "jitter_between is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    let r = if random.is_nan() {
        0.0
    } else {
        random.clamp(0.0, 1.0)
    };
    let min_ms = min.as_secs_f64() * 1_000.0;
    let span_ms = max.saturating_sub(min).as_secs_f64() * 1_000.0;
    Duration::from_secs_f64((min_ms + span_ms * r).round() / 1_000.0)
}

#[derive(Debug, Clone)]
pub struct PeerRetryOwner {
    failures: u32,
    reopens: Reopens,
    connected_at_mono_ms: Option<u64>,
    probe_pending: bool,
    stable_run: Duration,
}

impl Default for PeerRetryOwner {
    fn default() -> Self {
        orbist_trace::skip!(
            "<PeerRetryOwner as Default>::default only constructs a path scheduling value with no transition to record"
        );
        Self::new()
    }
}

impl PeerRetryOwner {
    #[must_use]
    pub fn new() -> Self {
        orbist_trace::skip!(
            "PeerRetryOwner::new only constructs a path scheduling value with no transition to record"
        );
        Self::with_stable_run(STABLE_RUN)
    }

    #[must_use]
    pub fn with_stable_run(stable_run: Duration) -> Self {
        orbist_trace::skip!(
            "PeerRetryOwner::with_stable_run only constructs a path scheduling value with no transition to record"
        );
        Self {
            failures: 0,
            reopens: Reopens::default(),
            connected_at_mono_ms: None,
            probe_pending: false,
            stable_run,
        }
    }

    #[must_use]
    pub const fn failures(&self) -> u32 {
        orbist_trace::skip!(
            "PeerRetryOwner::failures is a read-only or arithmetic helper for the path scheduling; its caller records any transition"
        );
        self.failures
    }

    #[must_use]
    pub const fn is_connected(&self) -> bool {
        orbist_trace::skip!(
            "PeerRetryOwner::is_connected is a read-only or arithmetic helper for the path scheduling; its caller records any transition"
        );
        self.connected_at_mono_ms.is_some()
    }

    #[must_use]
    pub const fn is_probing(&self) -> bool {
        orbist_trace::skip!(
            "PeerRetryOwner::is_probing is a read-only or arithmetic helper for the path scheduling; its caller records any transition"
        );
        self.probe_pending
    }

    pub fn on_connected(&mut self, now_ms: u64) {
        orbist_trace::event!("remote.retry.connected");
        self.connected_at_mono_ms = Some(now_ms);
        self.probe_pending = false;
    }

    pub fn on_dial_failure(&mut self, random: f64) -> RetryDecision {
        orbist_trace::event!("remote.retry.dial_failed", "failures": self.failures);
        self.connected_at_mono_ms = None;
        self.probe_pending = false;
        let step = f64::from(self.failures);
        self.failures = self.failures.saturating_add(1);
        RetryDecision {
            delay: retry_delay(step, random, false),
            burst_capped: false,
            was_stable: false,
        }
    }

    pub fn on_disconnected(&mut self, now_ms: u64, random: f64) -> RetryDecision {
        orbist_trace::event!("remote.retry.disconnected", "failures": self.failures, "connected": self.connected_at_mono_ms.is_some());
        self.probe_pending = false;
        let ran = self
            .connected_at_mono_ms
            .take()
            .map_or(Duration::ZERO, |since| {
                Duration::from_millis(now_ms.saturating_sub(since))
            });
        if ran >= self.stable_run {
            self.failures = 0;
            self.reopens.reset();
            let _ = self.reopens.next(now_ms);
            return RetryDecision {
                delay: established_reconnect_delay(random),
                burst_capped: false,
                was_stable: true,
            };
        }
        let step = f64::from(self.failures);
        self.failures = self.failures.saturating_add(1);
        self.reopen(now_ms, retry_delay(step, random, false), random)
    }

    fn reopen(&mut self, now_ms: u64, backoff: Duration, random: f64) -> RetryDecision {
        orbist_trace::event!("remote.retry.reopen_scheduled", "backoff_s": backoff.as_secs_f64());
        if let Some(reopen_wait) = self.reopens.next(now_ms) {
            RetryDecision {
                delay: backoff.max(reopen_wait),
                burst_capped: false,
                was_stable: false,
            }
        } else {
            let burst_floor = jitter_between(BURST_PAUSE_MAX / 2, BURST_PAUSE_MAX, random);
            RetryDecision {
                delay: backoff.max(burst_floor),
                burst_capped: true,
                was_stable: false,
            }
        }
    }

    pub fn on_wake(&mut self, reason: WakeReason, fast_route: bool, now_ms: u64) -> WakeAction {
        orbist_trace::event!("remote.retry.wake", "connected": self.connected_at_mono_ms.is_some(), "fast_route": fast_route);
        if !reaches_retry_owner(reason) {
            return WakeAction::Ignore;
        }
        if self.connected_at_mono_ms.is_some() {
            if let Some(timeout) = probe_timeout(reason, fast_route) {
                self.probe_pending = true;
                return WakeAction::ProbePath { timeout };
            }
            return WakeAction::Ignore;
        }
        if resets_retry_backoff(reason) && self.reopens.has_budget(now_ms) {
            self.failures = 0;
            return WakeAction::RetryNow;
        }
        WakeAction::Ignore
    }

    pub fn on_probe_result(
        &mut self,
        now_ms: u64,
        outcome: ProbeOutcome,
        random: f64,
    ) -> ProbeAction {
        orbist_trace::event!("remote.retry.probe_result", "dead": outcome == ProbeOutcome::Dead);
        self.probe_pending = false;
        if outcome != ProbeOutcome::Dead {
            return ProbeAction::KeepPath;
        }
        ProbeAction::ReplacePath(self.on_disconnected(now_ms, random))
    }
}
