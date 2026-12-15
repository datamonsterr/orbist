use std::{collections::VecDeque, time::Duration};

use super::{established_reconnect_delay, retry_delay};

/// Longest restart backoff wait after a run ended (ported from GOAT 2 `pen_retry::RETRY`).
pub const RESTART_RETRY_MAX: Duration = Duration::from_secs(30);
/// Initial restart backoff wait when runs end quickly (ported from GOAT 2 `pen_retry::RESTART_FIRST`).
pub const RESTART_FIRST: Duration = Duration::from_secs(1);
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
/// Short probe timeout after a long suspension (ported from t3code `LONG_RESUME_PROBE_TIMEOUT`).
pub const LONG_RESUME_PROBE_TIMEOUT: Duration = Duration::from_millis(1_500);
/// Wall-vs-monotonic drift threshold that classifies an interval as sleep/resume or a clock jump.
pub const CLOCK_JUMP_THRESHOLD: Duration = Duration::from_secs(5);

/// Wait before the next run after one that lasted `ran`, given the previous wait `wait`.
///
/// Resets back to [`RESTART_FIRST`] only when `ran >= STABLE_RUN`.
#[must_use]
pub fn next_restart(wait: Duration, ran: Duration) -> Duration {
    if ran >= STABLE_RUN {
        RESTART_FIRST
    } else {
        wait.saturating_mul(2)
            .clamp(RESTART_FIRST, RESTART_RETRY_MAX)
    }
}

/// Reopen burst limiter for a flapping route (ported from GOAT 2 `pen_retry::Reopens`).
///
/// Uses injected millisecond timestamps (`now_ms`) so a backwards clock jump never panics
/// or produces a zero delay.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reopens {
    wait: Duration,
    last_ms: Option<u64>,
    recent_ms: VecDeque<u64>,
}

impl Reopens {
    /// Returns the wait before the next reopen at `now_ms`, or `None` once [`REOPEN_BURST`]
    /// reopens have already occurred inside [`REOPEN_WINDOW`].
    pub fn next(&mut self, now_ms: u64) -> Option<Duration> {
        let window_ms = u64::try_from(REOPEN_WINDOW.as_millis()).unwrap_or(u64::MAX);
        let quiet_ms = u64::try_from(REOPEN_QUIET.as_millis()).unwrap_or(u64::MAX);
        while self
            .recent_ms
            .front()
            .is_some_and(|&t| now_ms.saturating_sub(t) > window_ms)
        {
            self.recent_ms.pop_front();
        }
        if self.recent_ms.len() >= REOPEN_BURST {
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

    #[must_use]
    pub fn recent_count(&self) -> usize {
        self.recent_ms.len()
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

/// Whether this wake should probe an active path before considering replacement.
#[must_use]
pub const fn probes_active_path(reason: WakeReason) -> bool {
    matches!(
        reason,
        WakeReason::ApplicationActive
            | WakeReason::SleepResume
            | WakeReason::LongResume
            | WakeReason::ClockJump
            | WakeReason::NetworkChanged
    )
}

/// Probe deadline for a wake on an active path, given whether the active route is fast (LAN/loopback).
#[must_use]
pub const fn probe_timeout(reason: WakeReason, fast_route: bool) -> Option<Duration> {
    match reason {
        WakeReason::ApplicationActive => Some(CONNECTION_PROBE_TIMEOUT),
        WakeReason::LongResume => Some(LONG_RESUME_PROBE_TIMEOUT),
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

/// Detects a wall-clock jump (forward or backward) or sleep/resume gap relative to monotonic elapsed time.
#[must_use]
pub fn detect_clock_jump(
    previous_wall_ms: u64,
    current_wall_ms: u64,
    elapsed_monotonic: Duration,
    threshold: Duration,
) -> Option<WakeReason> {
    if current_wall_ms < previous_wall_ms {
        return Some(WakeReason::ClockJump);
    }
    let threshold_ms = u64::try_from(threshold.as_millis()).unwrap_or(u64::MAX);
    let wall_delta_ms = current_wall_ms - previous_wall_ms;
    let mono_ms = u64::try_from(elapsed_monotonic.as_millis()).unwrap_or(u64::MAX);
    let drift_ms = wall_delta_ms.abs_diff(mono_ms);
    if drift_ms < threshold_ms {
        return None;
    }
    if wall_delta_ms > mono_ms {
        let long_resume_ms = u64::try_from(STABLE_RUN.as_millis()).unwrap_or(u64::MAX);
        if drift_ms >= long_resume_ms {
            Some(WakeReason::LongResume)
        } else {
            Some(WakeReason::SleepResume)
        }
    } else {
        Some(WakeReason::ClockJump)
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
pub enum ProbeAction {
    KeepPath,
    ReplacePath,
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
/// Combines capped jittered exponential backoff, stable-run reset, flapping-route
/// reopen burst capping, and wake/clock-jump probe-before-replace with injected
/// clock (`now_ms`) and randomness (`random`).
#[derive(Debug, Clone)]
pub struct PeerRetryOwner {
    failures: u32,
    restart_wait: Duration,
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
            restart_wait: Duration::ZERO,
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
    pub const fn restart_wait(&self) -> Duration {
        self.restart_wait
    }

    #[must_use]
    pub const fn is_connected(&self) -> bool {
        self.connected_at_ms.is_some()
    }

    #[must_use]
    pub const fn is_probing(&self) -> bool {
        self.probe_pending
    }

    /// Marks the peer route as connected at `now_ms`.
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
        self.restart_wait = next_restart(self.restart_wait, Duration::ZERO);
        RetryDecision {
            delay: retry_delay(step, random, false),
            burst_capped: false,
            was_stable: false,
        }
    }

    /// Records a disconnect at `now_ms` and returns the next retry delay.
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
            self.restart_wait = RESTART_FIRST;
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
        self.restart_wait = next_restart(self.restart_wait, ran);
        let backoff = retry_delay(step, random, false);
        if let Some(reopen_wait) = self.reopens.next(now_ms) {
            RetryDecision {
                delay: backoff.max(reopen_wait),
                burst_capped: false,
                was_stable: false,
            }
        } else {
            self.restart_wait = RESTART_RETRY_MAX;
            let burst_floor = jitter_between(RESTART_RETRY_MAX / 2, RESTART_RETRY_MAX, random);
            RetryDecision {
                delay: backoff.max(burst_floor),
                burst_capped: true,
                was_stable: false,
            }
        }
    }

    /// Handles a wake or clock-jump event.
    ///
    /// While connected, requests probing the active path before replacing it.
    /// While disconnected, resets retry backoff when `resets_retry_backoff(reason)` is true.
    pub fn on_wake(&mut self, reason: WakeReason, fast_route: bool) -> WakeAction {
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
        if resets_retry_backoff(reason) {
            self.failures = 0;
            self.restart_wait = Duration::ZERO;
            return WakeAction::RetryNow;
        }
        WakeAction::Ignore
    }

    /// Resolves a pending wake probe.
    ///
    /// Keeps the current path when `healthy` is true; otherwise requests replacement
    /// and resets the retry ladder for immediate reconnect.
    pub fn on_probe_result(&mut self, now_ms: u64, healthy: bool) -> ProbeAction {
        self.probe_pending = false;
        if healthy {
            return ProbeAction::KeepPath;
        }
        self.connected_at_ms = None;
        self.failures = 0;
        self.restart_wait = Duration::ZERO;
        let _ = self.reopens.next(now_ms);
        ProbeAction::ReplacePath
    }
}
