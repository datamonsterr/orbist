use super::{retry::*, *};

const MS: fn(u64) -> Duration = Duration::from_millis;

#[test]
fn retry_delay_matches_v1_for_every_edge() {
    for huge in [
        100.0,
        1_024.0,
        10_000.0,
        9_007_199_254_740_991.0,
        f64::MAX,
        f64::INFINITY,
    ] {
        assert_eq!(retry_delay(huge, 0.0, false), MS(150_000));
        assert_eq!(retry_delay(huge, 0.5, false), MS(225_000));
        assert_eq!(retry_delay(huge, 1.0, false), MS(300_000));
    }
    assert_eq!(retry_delay(-1.0, 0.0, false), MS(1_000));
    assert_eq!(retry_delay(-1.0, 1.0, false), MS(2_000));
    assert_eq!(retry_delay(f64::NAN, 0.5, false), MS(1_500));
    assert_eq!(retry_delay(0.0, -1.0, false), MS(1_000));
    assert_eq!(retry_delay(0.0, 2.0, false), MS(2_000));
    assert_eq!(retry_delay(0.0, f64::NAN, false), MS(1_000));
    assert_eq!(retry_delay(0.0, f64::INFINITY, false), MS(2_000));
    assert_eq!(retry_delay(0.0, f64::NEG_INFINITY, false), MS(1_000));
    assert_eq!(retry_delay(3.0, 1.0, false), MS(16_000));
    assert_eq!(retry_delay(0.0, 0.0, true), MS(125));
    assert_eq!(retry_delay(0.0, 1.0, true), MS(250));
    assert_eq!(retry_delay(1.0, 1.0, true), MS(4_000));
}

#[test]
fn established_reconnect_delay_spreads_across_bounded_jitter() {
    assert_eq!(established_reconnect_delay(0.0), ESTABLISHED_RECONNECT_MIN);
    assert_eq!(established_reconnect_delay(1.0), ESTABLISHED_RECONNECT_MAX);
    assert_eq!(established_reconnect_delay(0.5), MS(1_500));
    assert_eq!(
        established_reconnect_delay(f64::NAN),
        ESTABLISHED_RECONNECT_MIN
    );
    assert_eq!(established_reconnect_delay(-1.0), ESTABLISHED_RECONNECT_MIN);
    assert_eq!(established_reconnect_delay(2.0), ESTABLISHED_RECONNECT_MAX);
    let spread: Vec<Duration> = (0..30)
        .map(|i| established_reconnect_delay(f64::from(i) / 29.0))
        .collect();
    assert!(
        spread
            .iter()
            .all(|d| (ESTABLISHED_RECONNECT_MIN..=ESTABLISHED_RECONNECT_MAX).contains(d))
    );
    assert!(spread[29].saturating_sub(spread[0]) >= MS(1500));
}
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PathraceFile {
    schema: String,
    direct_head_start_ms: u64,
    primary_head_start_ms: u64,
    fallback_head_start_ms: u64,
    dedup_cases: Vec<DedupCaseVec>,
    schedule_cases: Vec<ScheduleCaseVec>,
    transition_cases: Vec<TransitionCaseVec>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DedupCaseVec {
    name: String,
    direct_in: Vec<String>,
    relays_in: Vec<String>,
    fallback_in: Vec<String>,
    expected_out: Vec<DedupOutVec>,
}

#[derive(Deserialize)]
struct DedupOutVec {
    url: String,
    kind: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScheduleCaseVec {
    name: String,
    relay_won_last: bool,
    has_direct: bool,
    relay_count: usize,
    has_fallback: bool,
    direct_start_ms: u64,
    primary_relay_start_ms: u64,
    secondary_relay_start_ms: u64,
    fallback_start_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransitionCaseVec {
    name: String,
    initial_relay_won_last: bool,
    events: Vec<RaceEvent>,
    expected_outcome: RaceOutcome,
    expected_relay_won_last: bool,
    aborts_race_immediately: bool,
}

#[test]
fn conformance_04_pathrace_selection() -> serde_json::Result<()> {
    let f: PathraceFile = serde_json::from_str(include_str!("04-pathrace-selection.json"))?;
    assert_eq!(f.schema, "pen-conformance/1");
    assert_eq!(f.direct_head_start_ms, DEFAULT_DIRECT_HEAD_START_MS);
    assert_eq!(f.primary_head_start_ms, DEFAULT_PRIMARY_HEAD_START_MS);
    assert_eq!(f.fallback_head_start_ms, DEFAULT_FALLBACK_HEAD_START_MS);

    for dc in &f.dedup_cases {
        let got = plan_candidates(&dc.direct_in, &dc.relays_in, &dc.fallback_in);
        assert_eq!(got.len(), dc.expected_out.len(), "{}", dc.name);
        for (a, b) in got.iter().zip(&dc.expected_out) {
            assert_eq!(a.url, b.url, "{}", dc.name);
            let kind_str = match a.kind {
                CandidateKind::Direct => "direct",
                CandidateKind::PrimaryRelay => "primary_relay",
                CandidateKind::SecondaryRelay => "secondary_relay",
                CandidateKind::Fallback => "fallback",
            };
            assert_eq!(kind_str, b.kind, "{}", dc.name);
        }
    }

    for sc in &f.schedule_cases {
        let got = compute_schedule(
            sc.relay_won_last,
            sc.has_direct,
            sc.relay_count,
            sc.has_fallback,
        );
        assert_eq!(got.direct_start_ms, sc.direct_start_ms, "{}", sc.name);
        assert_eq!(
            got.primary_relay_start_ms, sc.primary_relay_start_ms,
            "{}",
            sc.name
        );
        assert_eq!(
            got.secondary_relay_start_ms, sc.secondary_relay_start_ms,
            "{}",
            sc.name
        );
        assert_eq!(got.fallback_start_ms, sc.fallback_start_ms, "{}", sc.name);
    }

    for tc in &f.transition_cases {
        let (outcome, relay_won, aborted) =
            evaluate_race_events(tc.initial_relay_won_last, &tc.events);
        assert_eq!(outcome, tc.expected_outcome, "{}", tc.name);
        assert_eq!(relay_won, tc.expected_relay_won_last, "{}", tc.name);
        assert_eq!(aborted, tc.aborts_race_immediately, "{}", tc.name);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DirectHintVectors {
    version: String,
    go_stored_to_rust: Vec<GoStoredToRust>,
    rust_answer_to_go: Vec<RustAnswerToGo>,
    rust_snapshot_rejects: Vec<String>,
    relays: Vec<RelayHandoff>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoStoredToRust {
    stored: String,
    shared: Option<String>,
    rust_dials: bool,
}

#[derive(Deserialize)]
struct RustAnswerToGo {
    answer: String,
    stored: Option<String>,
}

#[derive(Deserialize)]
struct RelayHandoff {
    offered: String,
    allowed: Option<String>,
}

#[test]
fn conformance_direct_hint_handoff() -> serde_json::Result<()> {
    let v: DirectHintVectors = serde_json::from_str(include_str!("06-direct-hint-handoff.json"))?;
    assert_eq!(v.version, "pen-conformance/1");
    for c in &v.go_stored_to_rust {
        assert!(
            shared_direct_candidate(&c.stored).is_none(),
            "Rust must never take Go's stored spelling {:?}",
            c.stored
        );
        match &c.shared {
            Some(shared) => assert_eq!(
                shared_direct_candidate(shared).is_some(),
                c.rust_dials,
                "shared {shared:?}"
            ),
            None => assert!(!c.rust_dials),
        }
    }
    for c in &v.rust_answer_to_go {
        if shared_direct_candidate(&c.answer).is_some() {
            assert!(
                c.stored.is_some(),
                "Go drops {:?}, which Rust would hand it",
                c.answer
            );
        }
    }
    for raw in &v.rust_snapshot_rejects {
        assert!(shared_direct_candidate(raw).is_none(), "Rust took {raw:?}");
    }
    for c in &v.relays {
        let got = relay_key(&c.offered)
            .filter(|url| url == "https://goat2-pen-relay.pos090001.workers.dev");
        assert_eq!(got, c.allowed);
    }
    Ok(())
}

const PEER: [u8; 32] = [3; 32];
const AFTER: Cursor = Cursor { epoch: 1, seq: 10 };
fn direct() -> [String; 1] {
    ["ws://10.0.0.1:123".into()]
}
fn relays() -> [String; 2] {
    [
        "https://primary.example".into(),
        "https://second.example".into(),
    ]
}

fn relayed() -> Link {
    let mut link = Link::new(PEER);
    let a = link.race(&direct(), &relays(), &[]).remove(2);
    assert!(link.commit(a, PEER, None, MS(250)));
    link
}

#[test]
fn a_relayed_link_moves_onto_a_direct_path_without_a_disconnect() {
    let mut link = relayed();
    assert!(link.race(&direct(), &relays(), &[]).is_empty());
    assert!(link.caught_up(AFTER));
    let mut attempts = link.race(&direct(), &relays(), &[]);
    let newer = Cursor { seq: 12, ..AFTER };
    assert!(link.caught_up(newer));
    assert!(link.commit(attempts.remove(0), PEER, Some(AFTER), MS(30)));
    assert!(!link.commit(attempts.remove(0), PEER, Some(AFTER), UPGRADE_TIMEOUT));
    assert!(!link.caught_up(AFTER));
    assert_eq!(link.resume_from(), Some(newer));
    assert!(link.race(&direct(), &relays(), &[]).is_empty());
    link.disconnected();
    let mut reconnect = link.race(&direct(), &relays(), &[]);
    assert_eq!(reconnect[1].window().0, MS(100));
    assert_eq!(reconnect[1].after(), Some(newer));
    assert!(link.commit(reconnect.remove(1), PEER, Some(newer), MS(100)));
    link.disconnected();
    assert_eq!(link.race(&direct(), &relays(), &[])[1].window().0, MS(0));
}

#[test]
fn a_stalled_direct_open_still_lets_the_primary_relay_upgrade_run() {
    let mut link = relayed();
    assert!(link.caught_up(AFTER));
    let mut attempts = link.race(&direct(), &relays(), &[]);
    assert!(!link.commit(attempts.remove(0), PEER, Some(AFTER), UPGRADE_TIMEOUT));
    assert!(link.commit(attempts.remove(0), PEER, Some(AFTER), UPGRADE_TIMEOUT));
    assert_eq!(
        link.active().map(|c| c.kind),
        Some(CandidateKind::PrimaryRelay)
    );
}

#[test]
fn a_refused_commit_drops_the_candidate_and_keeps_the_relay() {
    let mut link = relayed();
    assert!(link.caught_up(AFTER));
    for (peer, accepted) in [
        ([0; 32], Some(AFTER)),
        (PEER, None),
        (PEER, Some(Cursor { seq: 11, ..AFTER })),
    ] {
        let a = link.race(&direct(), &[], &[]).remove(0);
        assert!(!link.commit(a, peer, accepted, MS(1)));
    }
    let a = link.race(&direct(), &[], &[]).remove(0);
    link.begin_replay();
    assert!(link.caught_up(AFTER));
    assert!(!link.commit(a, PEER, Some(AFTER), MS(1)));
    assert_eq!(
        link.active().map(|c| c.kind),
        Some(CandidateKind::SecondaryRelay)
    );
    let a = link.race(&direct(), &[], &[]).remove(0);
    link.disconnected();
    assert!(!link.commit(a, PEER, Some(AFTER), MS(1)));
    assert!(link.active().is_none());
}

#[test]
fn relay_free_stays_relay_free_even_with_fallback() {
    assert_eq!(
        plan_candidates(&["ws://127.0.0.1:55".into()], &[], &relays()).len(),
        0
    );
    assert_eq!(
        plan_candidates(&[], &["https://bad@host".into()], &relays()).len(),
        0
    );
}

#[test]
fn only_a_live_attempt_in_its_window_can_win() {
    let mut link = Link::new(PEER);
    let mut race = link.race(&direct(), &relays(), &[]);
    assert!(!link.commit(race.remove(1), PEER, None, MS(99)));
    assert!(!link.commit(race.remove(0), PEER, None, OPEN_TIMEOUT));
    link.cancel();
    assert!(!link.commit(race.remove(0), PEER, None, MS(251)));
    assert!(link.active().is_none());
    assert_eq!(link.race(&direct(), &relays(), &[])[1].window().0, MS(100));
}

#[test]
fn direct_addresses_prefer_lan_then_tailnet_then_loopback_then_public() {
    let public: SocketAddr = ([203, 0, 113, 10], 47625).into();
    let loopback: SocketAddr = ([127, 0, 0, 1], 47625).into();
    let tailnet: SocketAddr = ([100, 90, 10, 5], 47625).into();
    let lan: SocketAddr = ([192, 168, 1, 20], 47625).into();
    let zero_port: SocketAddr = ([10, 0, 0, 5], 0).into();
    let ordered = order_direct_addresses(&[public, loopback, tailnet, lan, lan, zero_port]);
    assert_eq!(ordered, vec![lan, tailnet, loopback, public]);
    assert_eq!(classify_direct_address(lan), AddressClass::Lan);
    assert_eq!(classify_direct_address(tailnet), AddressClass::Tailnet);
    assert_eq!(classify_direct_address(loopback), AddressClass::Loopback);
    assert_eq!(classify_direct_address(public), AddressClass::Public);
}

#[test]
fn session_health_separates_freshness_from_connection_and_auth() {
    let mut health = SessionHealth::disconnected(true, Some("relay disabled".to_owned()));
    assert_eq!(health.connection, ConnectionState::Disconnected);
    assert_eq!(health.authentication, AuthState::Unverified);
    assert!(health.config_ready);
    assert!(health.stale);
    health.last_contact_ms = Some(10_000);
    health.refresh_staleness(12_000, 5_000);
    assert!(!health.stale);
    health.refresh_staleness(20_000, 5_000);
    assert!(health.stale);
    assert_eq!(slots_for_mesh_size(8), DIAL_SLOTS);
    assert_eq!(slots_for_mesh_size(128), 8);
    assert_eq!(slots_for_mesh_size(1_000), MAX_DIAL_SLOTS);
}

#[test]
fn flapping_route_hits_reopen_burst_cap() {
    let mut reopens = Reopens::default();
    let t0 = 10_000_u64;
    assert_eq!(reopens.next(t0), Some(MS(250)));
    assert_eq!(reopens.next(t0 + 300), Some(MS(500)));
    assert_eq!(reopens.next(t0 + 900), Some(MS(1_000)));
    assert_eq!(reopens.next(t0 + 2_000), Some(MS(2_000)));
    assert_eq!(reopens.next(t0 + 4_100), Some(MS(4_000)));
    assert_eq!(reopens.next(t0 + 8_200), Some(MS(4_000)));
    assert_eq!(reopens.next(t0 + 12_300), Some(MS(4_000)));
    assert_eq!(reopens.next(t0 + 16_400), Some(MS(4_000)));
    assert_eq!(reopens.next(t0 + 20_500), None, "9th reopen in 60s window");

    // Quiet gap resets wait back to REOPEN_FIRST.
    let mut quiet = Reopens::default();
    assert_eq!(quiet.next(t0), Some(MS(250)));
    assert_eq!(quiet.next(t0 + 31_000), Some(MS(250)));

    // Through PeerRetryOwner: rapid connect/disconnect flaps hit burst_capped=true.
    let mut owner = PeerRetryOwner::new();
    let mut now = 100_000_u64;
    for i in 0..REOPEN_BURST {
        owner.on_connected(now);
        now += 1_000;
        let decision = owner.on_disconnected(now, 0.5);
        assert!(
            !decision.burst_capped,
            "flap {i} should not be burst-capped yet"
        );
        assert!(!decision.was_stable);
    }
    owner.on_connected(now);
    now += 1_000;
    let capped = owner.on_disconnected(now, 0.0);
    assert!(capped.burst_capped);
    assert!(!capped.was_stable);
    assert!(capped.delay >= BURST_PAUSE_MAX / 2);
}

#[test]
fn backoff_resets_only_after_stable_period() {
    let mut owner = PeerRetryOwner::new();
    let d0 = owner.on_dial_failure(1.0);
    assert_eq!(d0.delay, MS(2_000));
    let d1 = owner.on_dial_failure(1.0);
    assert_eq!(d1.delay, MS(4_000));
    assert_eq!(owner.failures(), 2);

    // Connect and drop before STABLE_RUN (59s): backoff must NOT reset.
    owner.on_connected(10_000);
    assert_eq!(owner.failures(), 2);
    let short_drop = owner.on_disconnected(10_000 + 59_000, 1.0);
    assert!(!short_drop.was_stable);
    assert_eq!(owner.failures(), 3);
    assert_eq!(short_drop.delay, MS(8_000));

    // Connect and stay up for STABLE_RUN (60s): backoff resets to established jitter.
    owner.on_connected(100_000);
    let stable_drop = owner.on_disconnected(100_000 + 60_000, 0.5);
    assert!(stable_drop.was_stable);
    assert!(!stable_drop.burst_capped);
    assert_eq!(owner.failures(), 0);
    assert_eq!(stable_drop.delay, established_reconnect_delay(0.5));
}

#[test]
fn wake_with_healthy_probe_keeps_path_and_dead_probe_replaces_it() {
    assert!(resets_retry_backoff(WakeReason::ApplicationActive));
    assert!(resets_retry_backoff(WakeReason::SleepResume));
    assert!(resets_retry_backoff(WakeReason::LongResume));
    assert!(resets_retry_backoff(WakeReason::ClockJump));
    assert!(resets_retry_backoff(WakeReason::NetworkChanged));
    assert!(!resets_retry_backoff(WakeReason::ApplicationFocused));
    assert!(!resets_retry_backoff(WakeReason::CredentialsChanged));
    assert!(!reaches_retry_owner(WakeReason::ApplicationFocused));

    let mut owner = PeerRetryOwner::new();
    owner.on_connected(50_000);
    assert_eq!(
        owner.on_wake(WakeReason::ApplicationFocused, true, 60_000),
        WakeAction::Ignore
    );

    // Sleep/resume wake on active fast route probes first.
    assert_eq!(
        owner.on_wake(WakeReason::SleepResume, true, 65_000),
        WakeAction::ProbePath {
            timeout: QUICK_CONNECTION_PROBE_TIMEOUT
        }
    );
    assert!(owner.is_probing());
    assert_eq!(
        owner.on_probe_result(70_000, ProbeOutcome::Alive, 0.5),
        ProbeAction::KeepPath
    );
    assert!(owner.is_connected());
    assert!(!owner.is_probing());

    // An inconclusive probe keeps the path as well.
    assert!(matches!(
        owner.on_wake(WakeReason::NetworkChanged, true, 70_500),
        WakeAction::ProbePath { .. }
    ));
    assert_eq!(
        owner.on_probe_result(71_000, ProbeOutcome::Inconclusive, 0.5),
        ProbeAction::KeepPath
    );
    assert!(owner.is_connected());

    // Clock jump wake on remote route probes with remote timeout; a dead probe replaces the path.
    assert_eq!(
        owner.on_wake(WakeReason::ClockJump, false, 74_000),
        WakeAction::ProbePath {
            timeout: CONNECTION_PROBE_TIMEOUT
        }
    );
    let ProbeAction::ReplacePath(replace) = owner.on_probe_result(75_000, ProbeOutcome::Dead, 0.5)
    else {
        panic!("a dead probe must replace the path");
    };
    assert!(!replace.burst_capped);
    assert!(!replace.was_stable);
    assert!(replace.delay >= REOPEN_FIRST);
    assert!(!owner.is_connected());
    assert_eq!(owner.failures(), 1);

    // While disconnected in backoff with reopen budget, a network change resets backoff immediately.
    let _ = owner.on_dial_failure(0.5);
    let _ = owner.on_dial_failure(0.5);
    assert_eq!(owner.failures(), 3);
    assert_eq!(
        owner.on_wake(WakeReason::NetworkChanged, false, 80_000),
        WakeAction::RetryNow
    );
    assert_eq!(owner.failures(), 0);
    assert_eq!(
        owner.on_wake(WakeReason::CredentialsChanged, false, 81_000),
        WakeAction::Ignore
    );
}

#[test]
fn burst_cap_holds_through_both_disconnect_and_probe_paths() {
    // Probe path alone: the ninth probe-driven replacement inside the window is capped.
    let mut owner = PeerRetryOwner::new();
    let mut now = 200_000_u64;
    for i in 0..REOPEN_BURST {
        owner.on_connected(now);
        assert!(matches!(
            owner.on_wake(WakeReason::SleepResume, false, now),
            WakeAction::ProbePath { .. }
        ));
        now += 1_000;
        let ProbeAction::ReplacePath(decision) =
            owner.on_probe_result(now, ProbeOutcome::Dead, 0.0)
        else {
            panic!("probe {i} should replace");
        };
        assert!(!decision.burst_capped, "probe {i}");
        assert!(!decision.delay.is_zero(), "probe {i} must not be immediate");
    }
    owner.on_connected(now);
    let _ = owner.on_wake(WakeReason::SleepResume, false, now);
    now += 1_000;
    let ProbeAction::ReplacePath(capped) = owner.on_probe_result(now, ProbeOutcome::Dead, 0.0)
    else {
        panic!("a dead probe replaces the path");
    };
    assert!(capped.burst_capped);
    assert!(capped.delay >= BURST_PAUSE_MAX / 2);
    assert!(capped.delay <= RETRY_MAX);

    // Mixed: disconnects and probes share one budget.
    let mut owner = PeerRetryOwner::new();
    let mut now = 500_000_u64;
    for i in 0..REOPEN_BURST {
        owner.on_connected(now);
        now += 500;
        if i % 2 == 0 {
            assert!(!owner.on_disconnected(now, 0.0).burst_capped);
        } else {
            let _ = owner.on_wake(WakeReason::NetworkChanged, true, now);
            let ProbeAction::ReplacePath(decision) =
                owner.on_probe_result(now, ProbeOutcome::Dead, 0.0)
            else {
                panic!("replace expected");
            };
            assert!(!decision.burst_capped);
        }
    }
    owner.on_connected(now);
    assert!(owner.on_disconnected(now + 500, 0.0).burst_capped);

    // After the window slides past, the budget refills.
    owner.on_connected(now + 100_000);
    assert!(!owner.on_disconnected(now + 101_000, 0.0).burst_capped);
}

#[test]
fn dead_probe_climbs_backoff_ladder_and_resets_only_after_stable_run() {
    let mut owner = PeerRetryOwner::new();

    // Short-lived connections that fail wake probes climb the shared failure ladder.
    owner.on_connected(10_000);
    assert!(matches!(
        owner.on_wake(WakeReason::SleepResume, false, 15_000),
        WakeAction::ProbePath { .. }
    ));
    let ProbeAction::ReplacePath(first) = owner.on_probe_result(15_000, ProbeOutcome::Dead, 1.0)
    else {
        panic!("first dead probe must replace");
    };
    assert!(!first.was_stable);
    assert!(!first.burst_capped);
    assert_eq!(owner.failures(), 1);
    assert_eq!(first.delay, retry_delay(0.0, 1.0, false));

    owner.on_connected(20_000);
    assert!(matches!(
        owner.on_wake(WakeReason::NetworkChanged, true, 50_000),
        WakeAction::ProbePath { .. }
    ));
    let ProbeAction::ReplacePath(second) = owner.on_probe_result(50_000, ProbeOutcome::Dead, 1.0)
    else {
        panic!("second dead probe must replace");
    };
    assert!(!second.was_stable);
    assert_eq!(owner.failures(), 2);
    assert_eq!(second.delay, retry_delay(1.0, 1.0, false));

    owner.on_connected(60_000);
    assert!(matches!(
        owner.on_wake(WakeReason::LongResume, false, 119_999),
        WakeAction::ProbePath { .. }
    ));
    let ProbeAction::ReplacePath(third) = owner.on_probe_result(119_999, ProbeOutcome::Dead, 1.0)
    else {
        panic!("third dead probe must replace");
    };
    assert!(!third.was_stable);
    assert_eq!(owner.failures(), 3);
    assert_eq!(third.delay, retry_delay(2.0, 1.0, false));

    // A connection that stayed up for STABLE_RUN resets backoff on a dead probe.
    owner.on_connected(200_000);
    assert!(matches!(
        owner.on_wake(WakeReason::SleepResume, true, 260_000),
        WakeAction::ProbePath { .. }
    ));
    let ProbeAction::ReplacePath(stable) = owner.on_probe_result(260_000, ProbeOutcome::Dead, 0.5)
    else {
        panic!("stable dead probe must replace");
    };
    assert!(stable.was_stable);
    assert!(!stable.burst_capped);
    assert_eq!(owner.failures(), 0);
    assert_eq!(stable.delay, established_reconnect_delay(0.5));

    // A subsequent short-lived dead probe starts climbing again from step 0.
    owner.on_connected(270_000);
    assert!(matches!(
        owner.on_wake(WakeReason::ClockJump, false, 271_000),
        WakeAction::ProbePath { .. }
    ));
    let ProbeAction::ReplacePath(after_reset) =
        owner.on_probe_result(271_000, ProbeOutcome::Dead, 1.0)
    else {
        panic!("dead probe after stable reset must replace");
    };
    assert!(!after_reset.was_stable);
    assert_eq!(owner.failures(), 1);
    assert_eq!(after_reset.delay, retry_delay(0.0, 1.0, false));
}

#[test]
fn wake_during_capped_burst_is_ignored_and_recovers_after_window_without_spending_reopen() {
    let mut owner = PeerRetryOwner::new();
    let window_ms = u64::try_from(REOPEN_WINDOW.as_millis()).unwrap_or(u64::MAX);
    let t0 = 100_000_u64;
    let first_disconnect_ms = t0 + 1_000;
    let mut now = t0;
    for _ in 0..REOPEN_BURST {
        owner.on_connected(now);
        now += 1_000;
        let decision = owner.on_disconnected(now, 0.0);
        assert!(!decision.burst_capped);
    }
    let expected_failures = u32::try_from(REOPEN_BURST).expect("burst fits in u32");
    assert_eq!(owner.failures(), expected_failures);

    // While the sliding window is full, backoff-resetting wakes are ignored and preserve failures.
    for reason in [
        WakeReason::ApplicationActive,
        WakeReason::SleepResume,
        WakeReason::LongResume,
        WakeReason::ClockJump,
        WakeReason::NetworkChanged,
    ] {
        assert_eq!(
            owner.on_wake(reason, false, now + 500),
            WakeAction::Ignore,
            "{reason:?} must be ignored while burst-capped"
        );
        assert_eq!(owner.failures(), expected_failures);
    }

    // At the exact window edge (not strictly past), the oldest reopen is still in the window.
    let boundary = first_disconnect_ms + window_ms;
    assert_eq!(
        owner.on_wake(WakeReason::NetworkChanged, false, boundary),
        WakeAction::Ignore
    );
    assert_eq!(owner.failures(), expected_failures);

    // Once the oldest reopen expires, wake prunes it, resets failures, and retries immediately
    // without spending a reopen slot.
    let after_window = boundary + 1;
    assert_eq!(
        owner.on_wake(WakeReason::NetworkChanged, false, after_window),
        WakeAction::RetryNow
    );
    assert_eq!(owner.failures(), 0);
    // Repeated wakes while disconnected still do not consume the freed reopen slot.
    assert_eq!(
        owner.on_wake(WakeReason::SleepResume, false, after_window),
        WakeAction::RetryNow
    );

    // The single freed slot is still available for the next disconnect before the 2nd entry expires.
    owner.on_connected(after_window);
    assert!(!owner.on_disconnected(after_window + 100, 0.0).burst_capped);
    // Spending that slot fills the window again until the 2nd entry expires.
    owner.on_connected(after_window + 100);
    assert!(owner.on_disconnected(after_window + 200, 0.0).burst_capped);
}

#[test]
fn stays_up_is_measured_on_the_injected_monotonic_clock() {
    // A wall-clock step cannot reach the owner: only monotonic timestamps are accepted, so a
    // connection that is up 59 s on the monotonic clock is never stable, however the wall moved.
    let mut owner = PeerRetryOwner::new();
    owner.on_connected(1_000);
    assert!(!owner.on_disconnected(1_000 + 59_999, 0.5).was_stable);
    owner.on_connected(2_000);
    assert!(owner.on_disconnected(2_000 + 60_000, 0.5).was_stable);
}

#[test]
fn retry_owner_jitter_stays_within_bounds() {
    for sample in [-1.0, f64::NAN, 0.0, 0.25, 0.5, 0.75, 1.0, 2.0] {
        let mut owner = PeerRetryOwner::new();
        for step in 0..12_u32 {
            let decision = owner.on_dial_failure(sample);
            let min_expected = retry_delay(f64::from(step), 0.0, false);
            let max_expected = retry_delay(f64::from(step), 1.0, false);
            assert!(
                (min_expected..=max_expected).contains(&decision.delay),
                "step {step} sample {sample}: {:?} not in {:?}..={:?}",
                decision.delay,
                min_expected,
                max_expected
            );
            assert!(!decision.delay.is_zero());
            assert!(decision.delay <= RETRY_MAX);
        }
    }
    for _ in 0..64 {
        let sample = jitter_sample();
        assert!((0.0..=1.0).contains(&sample));
    }
}

#[test]
fn clock_jumps_forward_and_backward_use_the_same_threshold() {
    let mono = Duration::from_secs(5);
    let threshold = CLOCK_JUMP_THRESHOLD;
    // Normal tick and small slews in either direction are ignored.
    assert_eq!(detect_clock_jump(50_000, 55_000, mono, threshold), None);
    assert_eq!(detect_clock_jump(50_000, 55_800, mono, threshold), None);
    assert_eq!(detect_clock_jump(50_000, 54_999, mono, threshold), None);
    assert_eq!(detect_clock_jump(50_000, 54_200, mono, threshold), None);
    assert_eq!(
        detect_clock_jump(50_000, 50_001, mono, Duration::from_secs(10)),
        None
    );
    // Backwards: a tiny step is ignored, only one of at least the threshold counts.
    assert_eq!(
        detect_clock_jump(50_000, 49_999, Duration::from_millis(1), threshold),
        None
    );
    assert_eq!(
        detect_clock_jump(50_000, 49_000, Duration::from_millis(500), threshold),
        None
    );
    assert_eq!(
        detect_clock_jump(50_000, 49_999, mono, threshold),
        Some(WakeReason::ClockJump),
        "wall stalled a full threshold behind monotonic"
    );
    assert_eq!(
        detect_clock_jump(50_000, 50_000, Duration::from_secs(1), threshold),
        None
    );
    assert_eq!(
        detect_clock_jump(50_000, 45_000, mono, threshold),
        Some(WakeReason::ClockJump)
    );
    assert_eq!(
        detect_clock_jump(50_000, 40_000, Duration::from_secs(1), threshold),
        Some(WakeReason::ClockJump)
    );
    // Forwards: the same threshold, then sleep versus long resume.
    assert_eq!(detect_clock_jump(50_000, 59_999, mono, threshold), None);
    assert_eq!(
        detect_clock_jump(50_000, 60_000, mono, threshold),
        Some(WakeReason::SleepResume)
    );
    assert_eq!(
        detect_clock_jump(50_000, 65_000, Duration::from_secs(1), threshold),
        Some(WakeReason::SleepResume)
    );
    assert_eq!(
        detect_clock_jump(50_000, 120_000, Duration::from_secs(1), threshold),
        Some(WakeReason::LongResume)
    );
    assert_eq!(
        detect_clock_jump(50_000, 51_000, Duration::from_secs(1), threshold),
        None
    );
}

#[test]
fn long_resume_gives_non_direct_routes_a_longer_probe() {
    assert_eq!(
        probe_timeout(WakeReason::LongResume, true),
        Some(LONG_RESUME_PROBE_TIMEOUT)
    );
    let remote = probe_timeout(WakeReason::LongResume, false).expect("long resume probes");
    assert_eq!(remote, LONG_RESUME_REMOTE_PROBE_TIMEOUT);
    assert!(remote > LONG_RESUME_PROBE_TIMEOUT);
    assert_eq!(probe_timeout(WakeReason::ApplicationFocused, true), None);
    assert_eq!(probe_timeout(WakeReason::CredentialsChanged, false), None);
}

#[test]
fn backwards_timestamps_never_panic_or_produce_zero_delay() {
    let mut reopens = Reopens::default();
    assert_eq!(reopens.next(100_000), Some(REOPEN_FIRST));
    let backwards = reopens.next(50_000);
    assert!(backwards.is_some_and(|d| d >= REOPEN_FIRST && !d.is_zero()));

    let mut owner = PeerRetryOwner::new();
    owner.on_connected(100_000);
    // A timestamp earlier than the connect must not panic, count as stable, or be zero.
    let decision = owner.on_disconnected(40_000, 0.0);
    assert!(!decision.was_stable);
    assert!(!decision.delay.is_zero());
    assert!(decision.delay >= REOPEN_FIRST);
}
