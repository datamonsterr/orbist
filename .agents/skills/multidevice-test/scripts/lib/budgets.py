"""Time and new-bug budget enforcement plus error classification."""

from __future__ import annotations

import re
import time
from dataclasses import dataclass, field

CONTAINER_BUDGET_SECONDS: int = 45 * 60  # 45 minutes
REAL_BUDGET_SECONDS: int = 90 * 60  # 90 minutes
MAX_NEW_BUGS: int = 15  # > 15 new bugs stops testing, file only
HUMAN_WAIT_SECONDS: int = 30 * 60  # 30 minutes for batched needs-human steps
MAX_INFRA_RETRIES: int = 1

# Distinct failure classes: infra errors retry once; product failures never retry.
FAILURE_ENVIRONMENT = "environment"
FAILURE_INFRA = "infra"
FAILURE_PRODUCT = "product"
FAILURE_BLOCKED_TOOLING = "blocked: tooling"
FAILURE_BLOCKED_HUMAN = "blocked: human"


GLIBC_ERROR = re.compile(r"GLIBC_[\w.]+[^\n]*not found", re.I)
INSTALL_PYTHON3_ERROR = re.compile(
    r"install\s+python\s*3|python3\s*:\s*(?:command\s+)?not\s+found", re.I
)


def normalize_reason(reason: str) -> str:
    reason = re.sub(r"\b(?:c[123]|thinkbook|tophost|dat-home)\b", "<host>", reason.lower())
    return " ".join(reason.split())


@dataclass
class TierBudget:
    """Tracks elapsed time and new bug count for a tier run."""

    tier: str
    time_limit_seconds: int
    max_new_bugs: int = MAX_NEW_BUGS
    start_monotonic: float = field(default_factory=time.monotonic)
    new_bugs: int = 0
    fingerprints: set[tuple[str, str, str]] = field(default_factory=set)

    @classmethod
    def for_tier(cls, tier: str, start_monotonic: float | None = None) -> "TierBudget":
        limit = CONTAINER_BUDGET_SECONDS if tier == "containers" else REAL_BUDGET_SECONDS
        start = time.monotonic() if start_monotonic is None else start_monotonic
        return cls(tier=tier, time_limit_seconds=limit, start_monotonic=start)

    def elapsed_seconds(self, now: float | None = None) -> float:
        current = time.monotonic() if now is None else now
        return max(0.0, current - self.start_monotonic)

    def remaining_seconds(self, now: float | None = None) -> float:
        return max(0.0, self.time_limit_seconds - self.elapsed_seconds(now))

    def record_new_bug(self, count: int = 1) -> None:
        self.new_bugs += count

    def record_failure(self, journey: str, step: str, reason: str) -> None:
        fingerprint = (journey, step, normalize_reason(reason))
        if fingerprint not in self.fingerprints:
            self.fingerprints.add(fingerprint)
            self.record_new_bug()

    def check_stop(self, now: float | None = None) -> tuple[bool, str | None]:
        """Return (should_stop, reason) when any budget is exceeded."""
        if self.new_bugs > self.max_new_bugs:
            return (
                True,
                f"new bug cap exceeded ({self.new_bugs} > {self.max_new_bugs}); stop testing and file only",
            )
        elapsed = self.elapsed_seconds(now)
        if elapsed >= self.time_limit_seconds:
            return (
                True,
                f"{self.tier} tier time budget exceeded ({int(elapsed)}s >= {self.time_limit_seconds}s)",
            )
        return (False, None)


def environment_fix(text: str) -> str:
    if re.search(r"needs_human \(unlock\)|unlock thinkbook|locked (?:screen|session)|"
                 r"(?:screen|session) (?:is )?locked", text, re.I):
        return "unlock thinkbook"
    if re.search(r"\b(?:host|thinkbook|tophost|dat-home) (?:is )?offline\b|no route to host", text, re.I):
        return "bring the offline host online"
    if re.search(r"missing user auth|user auth(?:entication)? (?:missing|required)|not logged into github", text, re.I):
        return "sign in with the required user account"
    return ""


def classify_error(exit_code: int, stderr: str) -> str:
    """Classify a command error as infra (retryable once) vs product failure."""
    if environment_fix(stderr):
        return FAILURE_ENVIRONMENT
    lower = stderr.lower()
    infra_markers = (
        "connection refused",
        "connection reset",
        "broken pipe",
        "ssh:",
        "temporary failure in name resolution",
        "network is unreachable",
        "timed out waiting for ssh",
        "container is not running",
        "docker daemon",
        "oci runtime exec failed",
        "command not found",
        "no such file",
        "missing binary",
        "missing-binary",
        "binary not found",
        "executable file not found",
        "cannot execute binary",
        "error while loading shared libraries",
    )
    if (exit_code in (124, 125, 126, 127, 255) or GLIBC_ERROR.search(stderr)
            or any(m in lower for m in infra_markers)
            or re.search(r"orbist(?:-headless)?:? not found", lower)):
        return FAILURE_INFRA
    return FAILURE_PRODUCT


def should_retry_error(failure_class: str, attempt: int) -> bool:
    """Retry at most once, and only for infra errors."""
    return failure_class == FAILURE_INFRA and attempt < MAX_INFRA_RETRIES
