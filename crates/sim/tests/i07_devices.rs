#![allow(clippy::unwrap_used, clippy::panic)]

use orbist_fleet::{Liveness, SessionError};
use orbist_protocol::{Progress, ProgressStep, ProtocolVersion, Refusal, Role, VIEW_FLOOR};
use orbist_sim::{Sim, SimError, attempt};

fn fleet() -> Sim {
    let mut sim = Sim::new("desk", "acme");
    sim.add("server", Role::Worker, "acme").unwrap();
    sim.add("phone", Role::Phone, "acme").unwrap();
    sim
}

fn move_progress() -> Progress {
    let step = |name: &str, done| ProgressStep {
        name: name.to_owned(),
        done,
    };
    Progress {
        stage: "copying".to_owned(),
        text: "Copying to the receiving machine".to_owned(),
        steps: Some(vec![step("prepare", true), step("copy", false)]),
    }
}

fn refusal(result: Result<(), SimError>) -> Refusal {
    match result {
        Err(SimError::Session(SessionError::Refused(refusal))) => refusal,
        other => panic!("expected refusal, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_phone_view_and_a_worker_pair_and_the_view_reads_progress() {
    let mut sim = fleet();
    sim.pair("server").await.unwrap();
    sim.pair("phone").await.unwrap();
    let work = attempt("ORB-1", "1");
    sim.assign("server", &work).unwrap();
    assert!(matches!(
        sim.assign("phone", &attempt("ORB-2", "1")),
        Err(SimError::Refused(Refusal::OutOfScope))
    ));
    sim.sync("server").await.unwrap();
    sim.record_progress(&work, move_progress()).unwrap();

    sim.watch("phone", &work).unwrap();
    sim.sync("phone").await.unwrap();
    assert_eq!(sim.progress("phone"), Some(move_progress()));
}

#[tokio::test(start_paused = true)]
async fn an_older_view_peer_falls_back_to_stage_and_text() {
    let mut sim = fleet();
    sim.set_version(
        "phone",
        ProtocolVersion {
            major: VIEW_FLOOR,
            minor: 0,
        },
    )
    .unwrap();
    sim.pair("server").await.unwrap();
    sim.pair("phone").await.unwrap();
    let work = attempt("ORB-1", "1");
    sim.assign("server", &work).unwrap();
    sim.record_progress(&work, move_progress()).unwrap();

    sim.watch("phone", &work).unwrap();
    sim.sync("phone").await.unwrap();
    assert_eq!(
        sim.progress("phone"),
        Some(Progress {
            steps: None,
            ..move_progress()
        })
    );
}

#[tokio::test(start_paused = true)]
async fn the_home_changes_a_device_role_and_the_device_follows() {
    let mut sim = fleet();
    sim.pair("server").await.unwrap();
    sim.change_role("server", Role::Standby).unwrap();
    sim.sync("server").await.unwrap();
    assert_eq!(sim.role("server"), Some(Role::Standby));
    sim.assign("server", &attempt("ORB-1", "1")).unwrap();

    sim.change_role("server", Role::Phone).unwrap();
    sim.sync("server").await.unwrap();
    assert_eq!(sim.role("server"), Some(Role::Phone));
    assert!(sim.assign("server", &attempt("ORB-2", "1")).is_err());
}

#[tokio::test(start_paused = true)]
async fn a_removed_device_stays_out_until_it_rejoins_with_a_new_offer() {
    let mut sim = fleet();
    let first = sim.offer("phone", Role::Phone).unwrap();
    sim.enroll("phone", &first).await.unwrap();
    sim.remove("phone").unwrap();
    assert_eq!(refusal(sim.sync("phone").await), Refusal::Revoked);
    assert_eq!(sim.liveness("phone"), Some(Liveness::Revoked));
    assert_eq!(
        refusal(sim.enroll("phone", &first).await),
        Refusal::CredentialReused
    );
    sim.pair("phone").await.unwrap();
    assert_eq!(sim.liveness("phone"), Some(Liveness::Online));
}
