use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenCounts {
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexUsage {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_write_input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_output_tokens: u64,
    pub total_tokens: Option<u64>,
}

impl From<CodexUsage> for TokenCounts {
    fn from(delta: CodexUsage) -> Self {
        orbist_trace::skip!(
            "<TokenCounts as From < CodexUsage >>::from only constructs a usage accounting value with no transition to record"
        );
        let cache_read_tokens = delta.cached_input_tokens;
        let cache_write_tokens = delta.cache_write_input_tokens;
        let input_tokens = delta
            .input_tokens
            .saturating_sub(cache_read_tokens.saturating_add(cache_write_tokens));
        let (output_tokens, reasoning_tokens) = if delta.output_tokens
            >= delta.reasoning_output_tokens
            && delta
                .total_tokens
                .is_none_or(|total| total <= delta.input_tokens.saturating_add(delta.output_tokens))
        {
            (
                delta.output_tokens - delta.reasoning_output_tokens,
                delta.reasoning_output_tokens,
            )
        } else {
            (delta.output_tokens, delta.reasoning_output_tokens)
        };

        Self {
            input_tokens,
            cache_read_tokens,
            cache_write_tokens,
            output_tokens,
            reasoning_tokens,
        }
    }
}

impl TokenCounts {
    #[must_use]
    pub fn claude(
        input_tokens: u64,
        cache_read_tokens: u64,
        cache_creation_input_tokens: Option<u64>,
        short_ttl_cache_tokens: Option<u64>,
        long_ttl_cache_tokens: Option<u64>,
        output_tokens: u64,
        reasoning_tokens: u64,
    ) -> Option<Self> {
        orbist_trace::skip!(
            "TokenCounts::claude is an internal helper of the usage accounting with no externally visible transition of its own"
        );
        let cache_write_tokens = match (
            cache_creation_input_tokens,
            short_ttl_cache_tokens,
            long_ttl_cache_tokens,
        ) {
            (None, None, None) => return None,
            (None | Some(0), short, long) => short.unwrap_or(0).saturating_add(long.unwrap_or(0)),
            (Some(total), _, _) => total,
        };
        Some(Self {
            input_tokens,
            cache_read_tokens,
            cache_write_tokens,
            output_tokens,
            reasoning_tokens,
        })
    }

    #[must_use]
    pub fn is_zero(&self) -> bool {
        orbist_trace::skip!(
            "TokenCounts::is_zero is a read-only or arithmetic helper for the usage accounting; its caller records any transition"
        );
        self.input_tokens == 0
            && self.cache_read_tokens == 0
            && self.cache_write_tokens == 0
            && self.output_tokens == 0
            && self.reasoning_tokens == 0
    }

    #[must_use]
    pub fn total_input_tokens(&self) -> u64 {
        orbist_trace::skip!(
            "TokenCounts::total_input_tokens is a read-only or arithmetic helper for the usage accounting; its caller records any transition"
        );
        self.input_tokens
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    #[must_use]
    pub fn total_output_tokens(&self) -> u64 {
        orbist_trace::skip!(
            "TokenCounts::total_output_tokens is a read-only or arithmetic helper for the usage accounting; its caller records any transition"
        );
        self.output_tokens.saturating_add(self.reasoning_tokens)
    }

    #[must_use]
    pub fn total_tokens(&self) -> u64 {
        orbist_trace::skip!(
            "TokenCounts::total_tokens is a read-only or arithmetic helper for the usage accounting; its caller records any transition"
        );
        self.total_input_tokens()
            .saturating_add(self.total_output_tokens())
    }

    #[must_use]
    pub fn cache_hit_rate(&self) -> f64 {
        orbist_trace::skip!(
            "TokenCounts::cache_hit_rate is a read-only or arithmetic helper for the usage accounting; its caller records any transition"
        );
        let total_input = self.total_input_tokens();
        if total_input == 0 {
            return 0.0;
        }
        let shift = total_input.bit_width().saturating_sub(u32::BITS);
        let numerator = u32::try_from(self.cache_read_tokens >> shift).unwrap_or(u32::MAX);
        let denominator = u32::try_from(total_input >> shift)
            .unwrap_or(u32::MAX)
            .max(1);
        (f64::from(numerator) / f64::from(denominator)).clamp(0.0, 1.0)
    }

    pub fn add_assign(&mut self, other: &Self) {
        orbist_trace::skip!(
            "TokenCounts::add_assign is a read-only or arithmetic helper for the usage accounting; its caller records any transition"
        );
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(other.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
    }

    pub fn merge_max(&mut self, other: &Self) {
        orbist_trace::skip!(
            "TokenCounts::merge_max is a read-only or arithmetic helper for the usage accounting; its caller records any transition"
        );
        self.input_tokens = self.input_tokens.max(other.input_tokens);
        self.cache_read_tokens = self.cache_read_tokens.max(other.cache_read_tokens);
        self.cache_write_tokens = self.cache_write_tokens.max(other.cache_write_tokens);
        self.output_tokens = self.output_tokens.max(other.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.max(other.reasoning_tokens);
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexSnapshotTracker {
    last_totals: Option<CodexUsage>,
}

impl CodexSnapshotTracker {
    #[must_use]
    pub fn record_snapshot(
        &mut self,
        total_usage: Option<CodexUsage>,
        last_usage: Option<CodexUsage>,
    ) -> Option<TokenCounts> {
        orbist_trace::skip!(
            "CodexSnapshotTracker::record_snapshot is an internal helper of the usage accounting with no externally visible transition of its own"
        );
        let delta = if let Some(total) = total_usage {
            let computed = match self.last_totals {
                Some(prev) if prev == total => return None,
                Some(prev)
                    if total.input_tokens >= prev.input_tokens
                        && total.cached_input_tokens >= prev.cached_input_tokens
                        && total.cache_write_input_tokens >= prev.cache_write_input_tokens
                        && total.output_tokens >= prev.output_tokens
                        && total.reasoning_output_tokens >= prev.reasoning_output_tokens =>
                {
                    CodexUsage {
                        input_tokens: total.input_tokens - prev.input_tokens,
                        cached_input_tokens: total.cached_input_tokens - prev.cached_input_tokens,
                        cache_write_input_tokens: total.cache_write_input_tokens
                            - prev.cache_write_input_tokens,
                        output_tokens: total.output_tokens - prev.output_tokens,
                        reasoning_output_tokens: total.reasoning_output_tokens
                            - prev.reasoning_output_tokens,
                        total_tokens: match (total.total_tokens, prev.total_tokens) {
                            (Some(curr), Some(prior)) => Some(curr.saturating_sub(prior)),
                            _ => None,
                        },
                    }
                }
                Some(_) => last_usage.unwrap_or(total),
                None => total,
            };
            self.last_totals = Some(total);
            computed
        } else {
            last_usage?
        };
        let counts = TokenCounts::from(delta);
        (!counts.is_zero()).then_some(counts)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageEvent {
    pub tokens: Option<TokenCounts>,
    pub reported_cost_pico: Option<u64>,
    pub estimated_cost_pico: Option<u64>,
}

impl UsageEvent {
    pub fn merge_duplicate(&mut self, other: &Self) {
        orbist_trace::skip!(
            "UsageEvent::merge_duplicate is a read-only or arithmetic helper for the usage accounting; its caller records any transition"
        );
        match (&mut self.tokens, other.tokens) {
            (Some(current), Some(next)) => current.merge_max(&next),
            (None, Some(next)) => self.tokens = Some(next),
            _ => {}
        }
        self.reported_cost_pico = match (self.reported_cost_pico, other.reported_cost_pico) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        self.estimated_cost_pico = match (self.estimated_cost_pico, other.estimated_cost_pico) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotEvent {
    pub provider: String,
    pub dedup_key: Option<String>,
    pub event: UsageEvent,
}

#[must_use]
pub fn deduplicate_events(events: &[SnapshotEvent]) -> Vec<UsageEvent> {
    orbist_trace::skip!(
        "deduplicate_events is an internal helper of the usage accounting with no externally visible transition of its own"
    );
    let mut out: Vec<UsageEvent> = Vec::with_capacity(events.len());
    let mut seen: HashMap<(&str, &str), usize> = HashMap::new();
    for item in events {
        if let Some(key) = item.dedup_key.as_deref().filter(|s| !s.is_empty()) {
            let lookup = (item.provider.as_str(), key);
            if let Some(&idx) = seen.get(&lookup) {
                out[idx].merge_duplicate(&item.event);
            } else {
                let idx = out.len();
                out.push(item.event);
                seen.insert(lookup, idx);
            }
        } else {
            out.push(item.event);
        }
    }
    out
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageAggregate {
    pub tokens: Option<TokenCounts>,
    pub reported_cost_pico: Option<u64>,
    pub estimated_cost_pico: Option<u64>,
    pub unpriced_event_count: usize,
}

impl UsageAggregate {
    #[must_use]
    pub fn effective_cost_pico(&self) -> Option<u64> {
        orbist_trace::skip!(
            "UsageAggregate::effective_cost_pico is a read-only or arithmetic helper for the usage accounting; its caller records any transition"
        );
        if self.unpriced_event_count > 0 {
            return None;
        }
        match (self.reported_cost_pico, self.estimated_cost_pico) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (a, b) => a.or(b),
        }
    }

    #[must_use]
    pub fn billed_cost_pico(&self) -> Option<u64> {
        orbist_trace::skip!(
            "UsageAggregate::billed_cost_pico is a read-only or arithmetic helper for the usage accounting; its caller records any transition"
        );
        if self.unpriced_event_count > 0 || self.estimated_cost_pico.is_some() {
            return None;
        }
        self.reported_cost_pico
    }
}

#[must_use]
pub fn aggregate(events: &[UsageEvent]) -> UsageAggregate {
    orbist_trace::skip!(
        "aggregate is a read-only or arithmetic helper for the usage accounting; its caller records any transition"
    );
    let mut totals = UsageAggregate {
        tokens: (!events.is_empty()).then(TokenCounts::default),
        ..Default::default()
    };
    for event in events {
        match (&mut totals.tokens, &event.tokens) {
            (Some(sum), Some(counts)) => sum.add_assign(counts),
            _ => totals.tokens = None,
        }
        if let Some(rep) = event.reported_cost_pico {
            totals.reported_cost_pico =
                Some(totals.reported_cost_pico.unwrap_or(0).saturating_add(rep));
        } else if let Some(est) = event.estimated_cost_pico {
            totals.estimated_cost_pico =
                Some(totals.estimated_cost_pico.unwrap_or(0).saturating_add(est));
        } else {
            totals.unpriced_event_count += 1;
        }
    }
    totals
}

#[cfg(test)]
mod tests;
