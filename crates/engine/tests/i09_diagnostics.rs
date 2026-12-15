use orbist_engine::diagnostics::{Corpus, Event, FreezeRecorder, Issue, Score, evaluate};
use orbist_routing::forecast::{Quota, Subscription, plan};

const FIXTURE: &str = r#"{"version":1,"kind":"dispatch","id":2,"at":100}
{"version":1,"kind":"supervision","id":2,"at":103}
{"version":1,"kind":"dispatch","id":9,"at":106}"#;

#[test]
fn record_freeze() {
    let mut recorder = FreezeRecorder::new(2, 100);
    for tick in [0, 10, 110, 115, 240, 350] {
        recorder.heartbeat(tick);
    }
    assert_eq!(recorder.stalls(), &[100, 125]);
    assert_eq!(recorder.dropped(), 1);
    recorder.heartbeat(360);
    recorder.heartbeat(460);
    assert_eq!(recorder.dropped(), 2);
}

#[test]
fn scrub_diagnostic_bundle() -> Result<(), serde_json::Error> {
    let corpus = Corpus::read(
        r#"{"version":1,"kind":"dispatch","id":1,"at":8,"auth":"token-canary","message":"secret-transcript"}
{"version":1,"kind":"error","id":2,"at":9,"error":{"cause":"token-canary secret-transcript"}}"#,
    );
    assert_eq!(corpus.events.len(), 2);
    for output in [
        format!("{corpus:?}"),
        corpus.export()?,
        serde_json::to_string_pretty(&corpus.events)?,
    ] {
        assert!(!output.contains("token-canary"));
        assert!(!output.contains("secret-transcript"));
    }
    assert_eq!(Corpus::read(&corpus.export()?).events, corpus.events);
    Ok(())
}

#[test]
fn replay_fixed_corpus() {
    let corpus = Corpus::read(FIXTURE);
    let replay = || {
        corpus.replay(500, 4, |clock, seed, event| {
            let account = plan(
                event.id,
                &[Subscription {
                    account: "local",
                    quota: Quota::Fresh(seed),
                    resets_in: None,
                }],
            )
            .unwrap_or("held");
            format!("{clock} {:?} {account}", event.kind)
        })
    };
    let golden = [
        "500 Dispatch local",
        "503 Supervision local",
        "506 Dispatch held",
    ];
    assert_eq!(replay(), golden);
    assert_eq!(replay(), golden);
}

#[test]
fn compare_extractors() {
    let corpus = Corpus::read(&format!(
        "{FIXTURE}\n{}",
        FIXTURE.lines().next().unwrap_or_default()
    ));
    let dispatch = corpus.compare(Event::Dispatch, &[2, 4, 9]);
    assert_eq!(dispatch.missing, [4]);
    assert_eq!(dispatch.duplicates, [2]);
    assert_eq!(dispatch.found, [2, 9]);
    let supervision = corpus.compare(Event::Supervision, &[2, 9]);
    assert_eq!(supervision.found, [2]);
    assert_eq!(supervision.missing, [9]);
    assert_eq!(supervision.duplicates, [0_u64; 0]);
}

#[test]
fn evaluate_tags_accounts() {
    let tags = evaluate(
        7,
        [
            ("fix", Some((7, "fix"))),
            ("docs", None),
            ("docs", Some((6, "fix"))),
            ("docs", Some((7, "fix"))),
        ],
    );
    let accounts = evaluate(
        7,
        [
            ("a", Some((7, "a"))),
            ("b", Some((7, "b"))),
            ("a", Some((5, "a"))),
        ],
    );
    assert_eq!(
        tags,
        Score {
            correct: 1,
            compared: 2,
            missing: 1,
            stale: 1
        }
    );
    assert_eq!(
        accounts,
        Score {
            correct: 2,
            compared: 2,
            missing: 0,
            stale: 1
        }
    );
}

#[test]
fn reject_incompatible_corpus() {
    let mixed = Corpus::read(&format!(
        "{{\"version\":1,\n{{\"version\":2,\"kind\":\"unknown\"}}\n{FIXTURE}"
    ));
    assert_eq!(
        mixed.issues,
        [(1, Issue::Malformed), (2, Issue::Unsupported(2))]
    );
    assert_eq!(mixed.events, Corpus::read(FIXTURE).events);
}
