use super::*;

#[test]
fn codex_cache_writes_and_reasoning_are_subsets() {
    let mut counts = TokenCounts::from(CodexUsage {
        input_tokens: 100_367,
        cached_input_tokens: 0,
        cache_write_input_tokens: 100_363,
        output_tokens: 366,
        reasoning_output_tokens: 210,
        total_tokens: Some(100_733),
    });
    assert_eq!(counts.input_tokens, 4);
    assert_eq!(counts.output_tokens, 156);
    counts.add_assign(
        &CodexUsage {
            input_tokens: 104_858,
            cached_input_tokens: 100_363,
            cache_write_input_tokens: 4493,
            output_tokens: 3224,
            reasoning_output_tokens: 699,
            total_tokens: Some(108_082),
        }
        .into(),
    );
    assert_eq!(counts.input_tokens, 6);
    assert_eq!(counts.cache_read_tokens, 100_363);
    assert_eq!(counts.cache_write_tokens, 104_856);
    assert_eq!(counts.total_tokens(), 208_815);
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

#[test]
fn codex_snapshot_tracker_suppresses_duplicates_and_computes_deltas() {
    let mut tracker = CodexSnapshotTracker::default();
    let first = CodexUsage {
        input_tokens: 1000,
        cached_input_tokens: 400,
        cache_write_input_tokens: 100,
        output_tokens: 200,
        reasoning_output_tokens: 50,
        total_tokens: Some(1200),
    };
    let delta1 = tracker.record_snapshot(Some(first), None);
    assert_eq!(
        delta1,
        Some(TokenCounts {
            input_tokens: 500,
            cache_read_tokens: 400,
            cache_write_tokens: 100,
            output_tokens: 150,
            reasoning_tokens: 50,
        })
    );
    assert_eq!(tracker.record_snapshot(Some(first), None), None);

    let second = CodexUsage {
        input_tokens: 1600,
        cached_input_tokens: 900,
        cache_write_input_tokens: 100,
        output_tokens: 350,
        reasoning_output_tokens: 80,
        total_tokens: Some(1950),
    };
    let delta2 = tracker.record_snapshot(Some(second), None);
    assert_eq!(
        delta2,
        Some(TokenCounts {
            input_tokens: 100,
            cache_read_tokens: 500,
            cache_write_tokens: 0,
            output_tokens: 120,
            reasoning_tokens: 30,
        })
    );
}

#[test]
fn deduplicate_events_collapses_duplicate_snapshots_and_refuses_estimate_billing() {
    let events = [
        SnapshotEvent {
            provider: "claude".into(),
            dedup_key: Some("msg-1".into()),
            event: UsageEvent {
                tokens: TokenCounts::claude(500, 1000, Some(200), None, None, 100, 0),
                reported_cost_pico: Some(50),
                estimated_cost_pico: Some(90),
            },
        },
        SnapshotEvent {
            provider: "claude".into(),
            dedup_key: Some("msg-1".into()),
            event: UsageEvent {
                tokens: TokenCounts::claude(500, 1000, Some(200), None, None, 180, 0),
                reported_cost_pico: Some(60),
                estimated_cost_pico: Some(95),
            },
        },
        SnapshotEvent {
            provider: "claude".into(),
            dedup_key: Some("msg-2".into()),
            event: UsageEvent {
                tokens: TokenCounts::claude(100, 0, Some(0), None, None, 50, 0),
                reported_cost_pico: None,
                estimated_cost_pico: Some(25),
            },
        },
    ];
    let collapsed = deduplicate_events(&events);
    assert_eq!(collapsed.len(), 2);
    let reported_only = aggregate(&collapsed[..1]);
    assert_eq!(reported_only.billed_cost_pico(), Some(60));
    assert_eq!(reported_only.tokens.map(|t| t.total_tokens()), Some(1880));

    let mixed = aggregate(&collapsed);
    assert_eq!(mixed.billed_cost_pico(), None);
    assert_eq!(mixed.reported_cost_pico, Some(60));
    assert_eq!(mixed.estimated_cost_pico, Some(25));
    assert_eq!(mixed.tokens.map(|t| t.total_tokens()), Some(2030));
}
