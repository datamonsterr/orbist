#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TokenCounts {
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
    pub fn claude(
        input_tokens: u64,
        cache_read_tokens: u64,
        cache_creation_input_tokens: Option<u64>,
        ephemeral_5m_input_tokens: Option<u64>,
        ephemeral_1h_input_tokens: Option<u64>,
        output_tokens: u64,
        reasoning_tokens: u64,
    ) -> Option<Self> {
        let cache_write_tokens = match (
            cache_creation_input_tokens,
            ephemeral_5m_input_tokens,
            ephemeral_1h_input_tokens,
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

    pub fn total_input_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    pub fn total_output_tokens(&self) -> u64 {
        self.output_tokens.saturating_add(self.reasoning_tokens)
    }

    pub fn total_tokens(&self) -> u64 {
        self.total_input_tokens()
            .saturating_add(self.total_output_tokens())
    }

    pub fn cache_hit_rate(&self) -> f64 {
        let total_input = self.total_input_tokens();
        if total_input == 0 {
            0.0
        } else {
            (self.cache_read_tokens as f64 / total_input as f64).clamp(0.0, 1.0)
        }
    }

    pub fn add_assign(&mut self, other: &Self) {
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
        self.input_tokens = self.input_tokens.max(other.input_tokens);
        self.cache_read_tokens = self.cache_read_tokens.max(other.cache_read_tokens);
        self.cache_write_tokens = self.cache_write_tokens.max(other.cache_write_tokens);
        self.output_tokens = self.output_tokens.max(other.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.max(other.reasoning_tokens);
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UsageEvent {
    pub tokens: Option<TokenCounts>,
    pub reported_cost_pico: Option<u64>,
    pub estimated_cost_pico: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UsageAggregate {
    pub tokens: Option<TokenCounts>,
    pub reported_cost_pico: Option<u64>,
    pub estimated_cost_pico: Option<u64>,
    pub unpriced_event_count: usize,
}

impl UsageAggregate {
    pub fn effective_cost_pico(&self) -> Option<u64> {
        if self.unpriced_event_count > 0 {
            return None;
        }
        match (self.reported_cost_pico, self.estimated_cost_pico) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (a, b) => a.or(b),
        }
    }
}

pub fn aggregate(events: &[UsageEvent]) -> UsageAggregate {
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
