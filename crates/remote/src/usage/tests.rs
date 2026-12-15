use super::*;

#[test]
fn codex_cache_writes_and_reasoning_are_subsets() {
    let mut counts = TokenCounts::from(CodexUsage {
        input_tokens: 100367,
        cached_input_tokens: 0,
        cache_write_input_tokens: 100363,
        output_tokens: 366,
        reasoning_output_tokens: 210,
        total_tokens: Some(100733),
    });
    assert_eq!(counts.input_tokens, 4);
    assert_eq!(counts.output_tokens, 156);
    counts.add_assign(
        &CodexUsage {
            input_tokens: 104858,
            cached_input_tokens: 100363,
            cache_write_input_tokens: 4493,
            output_tokens: 3224,
            reasoning_output_tokens: 699,
            total_tokens: Some(108082),
        }
        .into(),
    );
    assert_eq!(counts.input_tokens, 6);
    assert_eq!(counts.cache_read_tokens, 100363);
    assert_eq!(counts.cache_write_tokens, 104856);
    assert_eq!(counts.total_tokens(), 208815);
}

#[test]
fn codex_separate_reasoning_and_missing_total() {
    let mut usage = CodexUsage {
        input_tokens: 1000,
        cached_input_tokens: 400,
        cache_write_input_tokens: 0,
        output_tokens: 150,
        reasoning_output_tokens: 100,
        total_tokens: Some(1250),
    };
    assert_eq!(TokenCounts::from(usage).total_tokens(), 1250);
    usage.total_tokens = None;
    assert_eq!(TokenCounts::from(usage).total_tokens(), 1150);
}

#[test]
fn claude_stream_and_ttl_breakdown_count_once() -> Result<(), &'static str> {
    let mut stream = TokenCounts::claude(500, 2000, Some(1000), Some(600), Some(400), 100, 0)
        .ok_or("missing counts")?;
    stream.merge_max(
        &TokenCounts::claude(500, 2000, None, Some(600), Some(400), 180, 0)
            .ok_or("missing counts")?,
    );
    stream.add_assign(
        &TokenCounts::claude(200, 5000, Some(0), None, None, 400, 0).ok_or("missing counts")?,
    );
    assert_eq!(stream.cache_read_tokens, 7000);
    assert_eq!(stream.cache_write_tokens, 1000);
    assert_eq!(stream.total_tokens(), 9280);
    Ok(())
}

#[test]
fn aggregate_computes_weighted_cache_rate_and_costs() {
    let known_tokens = TokenCounts {
        input_tokens: 600,
        cache_read_tokens: 400,
        cache_write_tokens: 0,
        output_tokens: 150,
        reasoning_tokens: 100,
    };
    let reported_only_tokens = TokenCounts {
        input_tokens: 300,
        cache_read_tokens: 100,
        cache_write_tokens: 100,
        output_tokens: 50,
        reasoning_tokens: 0,
    };
    let unpriced_tokens = TokenCounts {
        input_tokens: 100,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        output_tokens: 50,
        reasoning_tokens: 0,
    };
    let events = [
        UsageEvent {
            tokens: Some(known_tokens),
            reported_cost_pico: None,
            estimated_cost_pico: Some(30),
        },
        UsageEvent {
            tokens: Some(reported_only_tokens),
            reported_cost_pico: Some(50),
            estimated_cost_pico: Some(60),
        },
        UsageEvent {
            tokens: Some(unpriced_tokens),
            ..Default::default()
        },
    ];
    assert_eq!(aggregate(&events[..2]).effective_cost_pico(), Some(80));
    let totals = aggregate(&events);
    assert_eq!(totals.tokens.map(|t| t.total_tokens()), Some(1950));
    assert_eq!(totals.tokens.map(|t| t.cache_hit_rate()), Some(0.3125));
    assert_eq!(totals.reported_cost_pico, Some(50));
    assert_eq!(totals.estimated_cost_pico, Some(30));
    assert_eq!(totals.unpriced_event_count, 1);
    assert_eq!(totals.effective_cost_pico(), None);
}

#[test]
fn unknown_is_distinct_from_zero() {
    assert_eq!(TokenCounts::claude(1, 2, None, None, None, 3, 0), None);
    assert_eq!(aggregate(&[]), UsageAggregate::default());
    let zero = UsageEvent {
        tokens: Some(TokenCounts::default()),
        reported_cost_pico: Some(0),
        estimated_cost_pico: Some(5),
    };
    assert_eq!(aggregate(&[zero]).effective_cost_pico(), Some(0));
    assert_eq!(aggregate(&[zero, UsageEvent::default()]).tokens, None);
}

#[test]
fn zero_input_yields_zero_cache_hit_rate_and_overflow_saturates() {
    let output_only = TokenCounts {
        output_tokens: 42,
        ..Default::default()
    };
    assert_eq!(output_only.cache_hit_rate(), 0.0);
    let mut huge = TokenCounts {
        input_tokens: u64::MAX - 5,
        cache_read_tokens: 100,
        output_tokens: 100,
        ..Default::default()
    };
    let duplicate = huge;
    huge.add_assign(&duplicate);
    assert_eq!(huge.input_tokens, u64::MAX);
    assert_eq!(huge.total_tokens(), u64::MAX);
}
