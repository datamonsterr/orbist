use std::{
    collections::VecDeque,
    hash::{BuildHasher, Hasher, RandomState},
    time::Duration,
};

use super::{established_reconnect_delay, retry_delay};

/// Longest pause once a flapping route hits the reopen burst cap (ported from GOAT 2 `pen_retry::RETRY`).
pub const BURST_PAUSE_MAX: Duration = Duration::from_secs(30);
/// A connection that stayed up at least this long resets retry backoff (ported from GOAT 2 `pen_retry::STABLE_RUN`).
pub const STABLE_RUN: Duration = Duration::from_secs(60);

/// First reopen wait within a flapping run (ported from GOAT 2 `pen_retry::REOPEN_FIRST`).
pub const REOPEN_FIRST: Duration = Duration::from_millis(250);
/// Maximum reopen wait within a flapping run (ported from GOAT 2 `pen_retry::REOPEN_MAX`).
pub const REOPEN_MAX: Duration = Duration::from_secs(4);
/// Quiet gap that resets the reopen wait back to [`REOPEN_FIRST`] (ported from GOAT 2 `pen_retry::REOPEN_QUIET`).
pub const REOPEN_QUIET: Duration = Duration::from_secs(30);
/// Sliding window over which reopen bursts are counted (ported from GOAT 2 `pen_retry::REOPEN_WINDOW`).
pub const REOPEN_WINDOW: Duration = Duration::from_secs(60);
/// Maximum reopens allowed inside [`REOPEN_WINDOW`] before capping the burst (ported from GOAT 2 `pen_retry::REOPEN_BURST`).
pub const REOPEN_BURST: usize = 8;

/// Default probe timeout for foreground or remote-route wake probes (ported from t3code `CONNECTION_PROBE_TIMEOUT`).
pub const CONNECTION_PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// Fast probe timeout for LAN/loopback resume or network-change probes (ported from t3code `QUICK_CONNECTION_PROBE_TIMEOUT`).
pub const QUICK_CONNECTION_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Short probe timeout after a long suspension on a fast route (ported from t3code `LONG_RESUME_PROBE_TIMEOUT`).
pub const LONG_RESUME_PROBE_TIMEOUT: Duration = Duration::from_millis(1_500);
/// Probe timeout after a long suspension on a relayed, SSH or other non-direct route, which needs more
/// than one round trip to prove it is alive after the network has just come back.
pub const LONG_RESUME_REMOTE_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// Wall-vs-monotonic drift threshold that classifies an interval as sleep/resume or a clock jump.
pub const CLOCK_JUMP_THRESHOLD: Duration = Duration::from_secs(5);

/// Uniform sample in `[0, 1)` for retry jitter.
#[must_use]
pub fn jitter_sample() -> f64 {
    let bits = RandomState::new().build_hasher().finish() >> 11;
    #[allow(clippy::cast_precision_loss)]
    let fraction = (bits as f64) / ((1_u64 << 53) as f64);
    fraction.clamp(0.0, 1.0)
}

/// Reopen burst limiter for a flapping route (ported from GOAT 2 `pen_retry::Reopens`).
///
/// Uses injected monotonic millisecond timestamps (`now_ms`, measured from any fixed origin
/// that never steps with the wall clock) so a clock jump cannot open or close the window.
/// A timestamp that still goes backwards never panics or produces a zero delay.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reopens {
    wait: Duration,
    last_ms: Option<u64>,
    recent_ms: VecDeque<u64>,
}

impl Reopens {
    fn prune(&mut self, now_ms: u64) {
        let window_ms = u64::try_from(REOPEN_WINDOW.as_millis()).unwrap_or(u64::MAX);
        while self
            .recent_ms
            .front()
            .is_some_and(|&t| now_ms.saturating_sub(t) > window_ms)
        {
            self.recent_ms.pop_front();
        }
    }

    /// Prunes expired reopen entries at `now_ms` and reports whether the sliding
    /// [`REOPEN_WINDOW`] still has budget, without spending another reopen.
    pub fn has_budget(&mut self, now_ms: u64) -> bool {
        self.prune(now_ms);
        self.recent_ms.len() < REOPEN_BURST
    }

    /// Returns the wait before the next reopen at `now_ms`, or `None` once [`REOPEN_BURST`]
    /// reopens have already occurred inside [`REOPEN_WINDOW`].
    pub fn next(&mut self, now_ms: u64) -> Option<Duration> {
        let quiet_ms = u64::try_from(REOPEN_QUIET.as_millis()).unwrap_or(u64::MAX);
        if !self.has_budget(now_ms) {
            return None;
        }
        self.recent_ms.push_back(now_ms);
        self.wait = match self.last_ms {
            Some(last) if now_ms.saturating_sub(last) < quiet_ms => {
                self.wait.saturating_mul(2).clamp(REOPEN_FIRST, REOPEN_MAX)
            }
            _ => REOPEN_FIRST,
        };
        self.last_ms = Some(now_ms);
        Some(self.wait)
    }

    pub fn reset(&mut self) {
        self.wait = Duration::ZERO;
        self.last_ms = None;
        self.recent_ms.clear();
    }
}

/// Wakeup taxonomy (ported from t3code `wakeups.ts` with clock-jump detection).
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

/// Whether this wake resets retry backoff while disconnected (ported from t3code `resetsRetryBackoff`).
#[must_use]
pub const fn resets_retry_backoff(reason: WakeReason) -> bool {
    matches!(
        reason,
        WakeReason::ApplicationActive
            | WakeReason::SleepResume
            | WakeReason::LongResume
            | WakeReason::ClockJump
            | WakeReason::NetworkChanged
    )
}

/// Whether this wake reaches the peer retry owner (ported from t3code `reachesConnectionSupervisor`).
#[must_use]
pub const fn reaches_retry_owner(reason: WakeReason) -> bool {
    !matches!(reason, WakeReason::ApplicationFocused)
}

/// Probe deadline for a wake on an active path, given whether the active route is fast (LAN/loopback).
#[must_use]
pub const fn probe_timeout(reason: WakeReason, fast_route: bool) -> Option<Duration> {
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

/// Classifies a check interval by how far the wall clock drifted from monotonic time.
///
/// `elapsed_monotonic` is the monotonic time since the previous check. The same `threshold`
/// applies in both directions: a wall clock that ran ahead by at least `threshold` is a
/// sleep or long resume, and one that ran behind by at least `threshold` is a clock jump.
/// Smaller steps in either direction (for example NTP slew) are ignored.
#[must_use]
pub fn detect_clock_jump(
    previous_wall_ms: u64,
    current_wall_ms: u64,
    elapsed_monotonic: Duration,
    threshold: Duration,
) -> Option<WakeReason> {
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

/// What a wake probe learned about the active path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// Proof of life: the path answered.
    Alive,
    /// Proof of death: the path reported a closed or failed connection.
    Dead,
    /// No proof either way before the deadline. The path is kept.
    Inconclusive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeAction {
    KeepPath,
    /// Replace the path after the decision's delay, honouring the reopen burst cap.
    ReplacePath(RetryDecision),
}

fn jitter_between(min: Duration, max: Duration, random: f64) -> Duration {
    let r = if random.is_nan() {
        0.0
    } else {
        random.clamp(0.0, 1.0)
    };
    let min_ms = min.as_secs_f64() * 1_000.0;
    let span_ms = max.saturating_sub(min).as_secs_f64() * 1_000.0;
    Duration::from_secs_f64((min_ms + span_ms * r).round() / 1_000.0)
}

/// Single retry owner per peer.
///
/// Combines capped jittered exponential backoff (the one ladder, [`retry_delay`]),
/// stable-run reset, flapping-route reopen burst capping, and wake/clock-jump
/// probe-before-replace. All times are injected: `now_ms` is monotonic milliseconds from a
/// fixed origin (never the wall clock) and `random` is a sample in `[0, 1]`.
#[derive(Debug, Clone)]
pub struct PeerRetryOwner {
    failures: u32,
    reopens: Reopens,
    connected_at_ms: Option<u64>,
    probe_pending: bool,
    stable_run: Duration,
}

impl Default for PeerRetryOwner {
    fn default() -> Self {
        Self::new()
    }
}

impl PeerRetryOwner {
    #[must_use]
    pub fn new() -> Self {
        Self::with_stable_run(STABLE_RUN)
    }

    #[must_use]
    pub fn with_stable_run(stable_run: Duration) -> Self {
        Self {
            failures: 0,
            reopens: Reopens::default(),
            connected_at_ms: None,
            probe_pending: false,
            stable_run,
        }
    }

    #[must_use]
    pub const fn failures(&self) -> u32 {
        self.failures
    }

    #[must_use]
    pub const fn is_connected(&self) -> bool {
        self.connected_at_ms.is_some()
    }

    #[must_use]
    pub const fn is_probing(&self) -> bool {
        self.probe_pending
    }

    /// Marks the peer route as connected at monotonic `now_ms`.
    ///
    /// Does not reset backoff yet; backoff resets only if the connection stays up for
    /// at least `stable_run`.
    pub fn on_connected(&mut self, now_ms: u64) {
        self.connected_at_ms = Some(now_ms);
        self.probe_pending = false;
    }

    /// Records a failed dial attempt and returns the capped jittered backoff delay.
    pub fn on_dial_failure(&mut self, random: f64) -> RetryDecision {
        self.connected_at_ms = None;
        self.probe_pending = false;
        let step = f64::from(self.failures);
        self.failures = self.failures.saturating_add(1);
        RetryDecision {
            delay: retry_delay(step, random, false),
            burst_capped: false,
            was_stable: false,
        }
    }

    /// Records a disconnect at monotonic `now_ms` and returns the next retry delay.
    ///
    /// Resets backoff only if the connection stayed up for at least `stable_run`.
    /// Caps rapid reopen bursts of a flapping route.
    pub fn on_disconnected(&mut self, now_ms: u64, random: f64) -> RetryDecision {
        self.probe_pending = false;
        let ran = self.connected_at_ms.take().map_or(Duration::ZERO, |since| {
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

    /// Spends one reopen of the flapping-route budget; once it is spent, pauses for a
    /// jittered [`BURST_PAUSE_MAX`] window instead.
    fn reopen(&mut self, now_ms: u64, backoff: Duration, random: f64) -> RetryDecision {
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

    /// Handles a wake or clock-jump event at monotonic `now_ms`.
    ///
    /// While connected, requests probing the active path before replacing it.
    /// While disconnected, resets retry backoff and retries immediately when
    /// `resets_retry_backoff(reason)` is true and the sliding reopen window still has budget.
    pub fn on_wake(&mut self, reason: WakeReason, fast_route: bool, now_ms: u64) -> WakeAction {
        if !reaches_retry_owner(reason) {
            return WakeAction::Ignore;
        }
        if self.connected_at_ms.is_some() {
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

    /// Resolves a pending wake probe at monotonic `now_ms`.
    ///
    /// Keeps the current path unless the probe proved it dead. An inconclusive probe keeps
    /// the path. A dead probe goes through [`Self::on_disconnected`], so failures climb the
    /// same ladder, only stable connections reset backoff, and the reopen burst cap holds.
    pub fn on_probe_result(
        &mut self,
        now_ms: u64,
        outcome: ProbeOutcome,
        random: f64,
    ) -> ProbeAction {
        self.probe_pending = false;
        if outcome != ProbeOutcome::Dead {
            return ProbeAction::KeepPath;
        }
        ProbeAction::ReplacePath(self.on_disconnected(now_ms, random))
    }
}
