#![allow(clippy::unwrap_used)]
use orbist_engine::execution::lease;
use orbist_headless::handoff::{Flow, LoginAttempt, VerifiedLogin};

#[test]
fn trusted_login() {
    for flow in [Flow::Browser, Flow::Device] {
        let scratch = tempfile::tempdir().unwrap();
        let mut db = orbist_store::Store::open(&scratch.path().join("db")).unwrap();
        let start = || LoginAttempt::start(flow, "screen", "worker", "codex", "alice", 10).unwrap();
        let proof = |attempt: &LoginAttempt| VerifiedLogin {
            challenge: attempt.challenge(),
            flow,
            screen: "screen",
            target: "worker",
            provider: "codex",
            account: "alice",
        };
        for i in 0..6 {
            let attempt = start();
            let mut verified = proof(&attempt);
            match i {
                0 => verified.target = "sibling",
                1 => verified.account = "bob",
                2 => verified.screen = "unknown",
                3 => verified.challenge = start().challenge(),
                4 => {
                    attempt.cancel();
                    continue;
                }
                _ => {}
            }
            assert!(
                attempt
                    .finish(&mut db, verified, if i == 5 { 10 } else { 9 })
                    .is_err()
            );
        }
        assert!(lease(&db, "alice").unwrap().is_none());
        assert!(lease(&db, "bob").unwrap().is_none());
        let attempt = start();
        let verified = proof(&attempt);
        assert_eq!(
            attempt.finish(&mut db, verified, 9).unwrap().holder,
            "worker"
        );
    }
}
