#![allow(clippy::unwrap_used, clippy::panic)]

use std::time::Duration;

use orbist_fleet::{Liveness, SessionError};
use orbist_net::NetError;
use orbist_protocol::{AttemptState, Refusal, Role};
use orbist_sim::{Sim, SimError, attempt};

fn fleet() -> Sim {
    let mut sim = Sim::new("desk", "acme");
    sim.add("server", Role::Worker, "acme").unwrap();
    sim.add("laptop", Role::Worker, "acme").unwrap();
    sim.add("stranger", Role::Worker, "elsewhere").unwrap();
    sim
}

fn refusal(result: Result<(), SimError>) -> Refusal {
    match result {
        Err(SimError::Session(SessionError::Refused {
            reason: refusal, ..
        })) => refusal,
        other => panic!("expected refusal, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn two_workers_pair_and_strangers_and_impostors_stay_out() {
    let mut sim = fleet();
    let server_offer = sim.offer("server", Role::Worker).unwrap();
    sim.enroll("server", &server_offer).await.unwrap();
    sim.pair("laptop").await.unwrap();

    assert_eq!(refusal(sim.pair("stranger").await), Refusal::ForeignTailnet);

    sim.add("impostor", Role::Worker, "acme").unwrap();
    assert_eq!(
        refusal(sim.enroll("impostor", &server_offer).await),
        Refusal::CredentialReused
    );

    sim.kill("desk");
    sim.impersonate("impostor", "desk");
    assert!(matches!(
        sim.sync("server").await,
        Err(SimError::Session(SessionError::Net(
            NetError::IdentityMismatch { .. }
        )))
    ));
    sim.restart("desk");
    sim.sync("server").await.unwrap();

    assert_eq!(sim.liveness("server"), Some(Liveness::Online));
    assert_eq!(sim.liveness("laptop"), Some(Liveness::Online));
    assert_eq!(sim.liveness("stranger"), None);
    assert_eq!(sim.liveness("impostor"), None);
}

#[tokio::test(start_paused = true)]
async fn work_continues_while_the_laptop_sleeps_and_is_recovered_on_wake() {
    let mut sim = fleet();
    sim.pair("server").await.unwrap();
    sim.pair("laptop").await.unwrap();
    let on_server = attempt("ORB-1", "1");
    let on_laptop = attempt("ORB-2", "1");
    sim.assign("server", &on_server).unwrap();
    sim.assign("laptop", &on_laptop).unwrap();
    sim.advance(Duration::from_secs(5)).await;

    sim.sleep_laptop("laptop");
    sim.complete("server", &on_server, "server output").unwrap();
    sim.advance(Duration::from_secs(60)).await;
    assert_eq!(sim.liveness("laptop"), Some(Liveness::Offline));
    assert_eq!(sim.liveness("server"), Some(Liveness::Online));
    assert_eq!(sim.state(&on_laptop), Some(AttemptState::Running));
    assert_eq!(
        sim.state(&on_server),
        Some(AttemptState::Completed {
            output: "server output".into()
        })
    );

    sim.complete("laptop", &on_laptop, "laptop output").unwrap();
    sim.wake("laptop");
    sim.advance(Duration::from_secs(5)).await;
    assert_eq!(sim.liveness("laptop"), Some(Liveness::Online));
    assert_eq!(
        sim.state(&on_laptop),
        Some(AttemptState::Completed {
            output: "laptop output".into()
        })
    );
    assert_eq!(sim.executions("laptop"), 1);
}

#[tokio::test(start_paused = true)]
async fn partitioned_worker_reconnects_after_healing() {
    let mut sim = fleet();
    sim.pair("server").await.unwrap();
    sim.partition("desk", "server");
    sim.advance(Duration::from_secs(60)).await;
    assert_eq!(sim.liveness("server"), Some(Liveness::Offline));
    sim.heal("desk", "server");
    sim.advance(Duration::from_secs(5)).await;
    assert_eq!(sim.liveness("server"), Some(Liveness::Online));
}
