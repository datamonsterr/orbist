"""Secret and canary redaction filter for reports, issues, and PR comments."""

from __future__ import annotations

import re
from typing import Any, Iterable

REDACTED = "[REDACTED]"

_SECRET_PATTERNS: tuple[re.Pattern[str], ...] = (
    # PEM private keys (multiline)
    re.compile(
        r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
        re.DOTALL,
    ),
    # GitHub tokens
    re.compile(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b"),
    re.compile(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b"),
    # Tailscale auth/API keys
    re.compile(r"\btskey-(?:auth|api|client)-[A-Za-z0-9_-]{10,}\b"),
    # Anthropic / OpenAI / generic sk- keys
    re.compile(r"\bsk-(?:ant-[A-Za-z0-9_-]+|[A-Za-z0-9_-]{20,})\b"),
    # Bearer tokens in headers or logs
    re.compile(r"(?i)(Bearer\s+)[A-Za-z0-9._~+/=-]{12,}"),
    # Explicit env assignments for secrets
    re.compile(
        r"(?i)\b((?:TS_AUTHKEY|ORBIST_CANARY(?:_[A-Z0-9]+)?|API_KEY|ACCESS_TOKEN|REFRESH_TOKEN|SECRET_KEY|PASSWORD|AUTH_TOKEN)\s*[=:]\s*)([^\s'\"`]+)"
    ),
    # Orbist canary token format
    re.compile(r"\bORBIST-CANARY-[A-Za-z0-9_-]{6,}\b"),
)


def redact_text(text: str, canaries: Iterable[str] = ()) -> str:
    """Redact any canary strings and known secret patterns from `text`."""
    if not text:
        return text

    result = text
    for canary in canaries:
        if canary and len(canary) >= 4:
            result = result.replace(canary, REDACTED)

    for pattern in _SECRET_PATTERNS:
        if pattern.groups == 2:
            result = pattern.sub(rf"\1{REDACTED}", result)
        elif pattern.groups == 1:
            result = pattern.sub(rf"\1{REDACTED}", result)
        else:
            result = pattern.sub(REDACTED, result)
    return result


def redact_structure(value: Any, canaries: Iterable[str] = ()) -> Any:
    """Recursively redact all strings inside dicts/lists/tuples."""
    canary_tuple = tuple(c for c in canaries if c)
    if isinstance(value, str):
        return redact_text(value, canary_tuple)
    if isinstance(value, list):
        return [redact_structure(item, canary_tuple) for item in value]
    if isinstance(value, tuple):
        return tuple(redact_structure(item, canary_tuple) for item in value)
    if isinstance(value, dict):
        return {k: redact_structure(v, canary_tuple) for k, v in value.items()}
    return value
