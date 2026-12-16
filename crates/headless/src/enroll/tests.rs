use std::{
    fs,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, Mutex},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use orbist_fleet::{
    Coordinator, Durable, ReplicaError,
    enrollment::{
        DEFAULT_ENROLLMENT_TTL_MS, EnrollmentApproval, EnrollmentDraft, EnrollmentError,
        EnrollmentRequest, EnrollmentResponse, EnrollmentRetrievalOp, EnrollmentStatus,
        WorkerProfile,
    },
};
use orbist_net::{Direct, KeyedTransport, MemoryNetwork, Roster, Transport};
use orbist_protocol::{DeviceKey, Message, Refusal, Role, Timestamp, nonce};
use orbist_store::{Change, Record, Scope, Store};

use super::{
    DEVICE_ID_FILE, EnrollErrorCode, EnrollFlowError, EnrollWireRequest, EnrollmentPhase,
    NetworkScope, PrepareConfig, PreparedEnrollment, RouteCandidate, RouteGuidanceError, RouteKind,
    apply_status_update, assess_route, build_retrieval, complete_pinned_pairing, device_id,
    exchange_wire_request, handle_wire_request, plan_enrollment_routes, prepare_or_resume,
    serve_enrollment_connection, state,
};
use crate::remote;

fn home_coordinator(
    dir: &std::path::Path,
) -> Result<(Coordinator, String, SocketAddr), Box<dyn std::error::Error>> {
    let home_dir = dir.join("home");
    fs::create_dir_all(&home_dir)?;
    let home_pin = remote::fingerprint(&home_dir)?;
    let address = SocketAddr::from(([127, 0, 0, 1], 4100));
    let identity = remote::keyed(&home_pin, "home");
    let store = Store::open(&home_dir.join("home.redb"))?;
    let coordinator = Coordinator::restore(identity, address, store)?;
    Ok((coordinator, home_pin, address))
}

fn reopen_coordinator(
    dir: &std::path::Path,
    home_pin: &str,
    address: SocketAddr,
) -> Result<Coordinator, Box<dyn std::error::Error>> {
    let home_dir = dir.join("home");
    let store = Store::open(&home_dir.join("home.redb"))?;
    Ok(Coordinator::restore(
        remote::keyed(home_pin, "home"),
        address,
        store,
    )?)
}

struct StaleStore(Store);

impl Durable for StaleStore {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        Ok(self.0.records(scope)?)
    }
    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        Ok(self.0.apply(changes)?)
    }
    fn authority(&self) -> Option<u64> {
        None
    }
}

fn verify_claimed_pairing(
    worker_dir: &std::path::Path,
    pending: &mut state::PendingEnrollment,
    worker_identity: &orbist_protocol::PeerIdentity,
    restarted_home: &mut Coordinator,
) -> Result<(), Box<dyn std::error::Error>> {
    let status_req = build_retrieval(
        worker_dir,
        pending,
        EnrollmentRetrievalOp::Status,
        "keyed",
        Timestamp(3_500),
    )?;
    let status_reply = restarted_home.retrieve_enrollment(&status_req, Timestamp(3_500))?;
    apply_status_update(worker_dir, pending, &status_reply)?;
    assert_eq!(pending.phase, EnrollmentPhase::Approved);

    let claim_req = build_retrieval(
        worker_dir,
        pending,
        EnrollmentRetrievalOp::Claim,
        "keyed",
        Timestamp(4_000),
    )?;
    let claimed = restarted_home.retrieve_enrollment(&claim_req, Timestamp(4_000))?;
    let EnrollmentResponse::Handoff(handoff) = claimed else {
        return Err("expected handoff".into());
    };

    let saved_json = fs::read_to_string(worker_dir.join("enroll-request.json"))?;
    let secret_encoded = URL_SAFE_NO_PAD.encode(handoff.offer.secret);
    assert!(!saved_json.contains(&secret_encoded));

    let second_claim = build_retrieval(
        worker_dir,
        pending,
        EnrollmentRetrievalOp::Claim,
        "keyed",
        Timestamp(4_100),
    )?;
    assert_eq!(
        restarted_home.retrieve_enrollment(&second_claim, Timestamp(4_100)),
        Err(EnrollmentError::AlreadyConsumed)
    );

    let welcome = complete_pinned_pairing(
        worker_dir,
        pending,
        &handoff,
        "keyed",
        &["heartbeat", "assignment"],
        restarted_home,
        Timestamp(4_500),
    )?;
    assert!(matches!(
        welcome,
        Message::Welcome {
            role: Role::Worker,
            ..
        }
    ));
    assert_eq!(restarted_home.confirms(worker_identity), Ok(()));
    assert!(
        restarted_home
            .capabilities(&worker_identity.node_key)
            .contains("heartbeat")
    );
    let final_saved =
        state::load(worker_dir)?.ok_or("expected persisted state after enrollment")?;
    assert_eq!(final_saved.phase, EnrollmentPhase::Enrolled);
    Ok(())
}

fn verify_stale_authority_rejection(
    dir: &std::path::Path,
    home_pin: String,
    home_addr: SocketAddr,
) -> Result<(), Box<dyn std::error::Error>> {
    let stale_store = StaleStore(Store::open(&dir.join("stale.redb"))?);
    let mut stale_home =
        Coordinator::restore(remote::keyed(&home_pin, "home"), home_addr, stale_store)?;
    let stale_key = DeviceKey::generate()?;
    let stale_req = EnrollmentRequest::sign(
        &stale_key,
        EnrollmentDraft {
            request_id: "req-stale".to_owned(),
            home_fingerprint: home_pin,
            worker: remote::keyed("fp-stale", "stale-box"),
            requested_role: Role::Worker,
            requested_profile: WorkerProfile::standard_worker(),
            created_at: Timestamp(100),
            expires_at: Timestamp(100 + DEFAULT_ENROLLMENT_TTL_MS),
        },
    )?;
    assert_eq!(
        stale_home.submit_enrollment(&stale_req, Timestamp(100)),
        Err(EnrollmentError::StaleAuthority)
    );
    Ok(())
}

#[tokio::test]
async fn end_to_end_unattended_enrollment_survives_terminal_closure_and_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let (home, home_pin, home_addr) = home_coordinator(temp.path())?;
    let worker_dir = temp.path().join("worker-alpha");
    let config =
        PrepareConfig::worker_default("vps-alpha".to_owned(), home_pin.clone(), vec![home_addr]);

    let prepared = prepare_or_resume(&worker_dir, &config, Timestamp(1_000))?;
    let PreparedEnrollment::Created {
        state: initial_state,
        request,
    } = prepared
    else {
        return Err("expected fresh enrollment creation".into());
    };
    let req_id = initial_state.request_id.clone();
    let expected_code = initial_state.compare_code.clone();

    let shared_home = Arc::new(Mutex::new(home));
    let network = MemoryNetwork::default();
    let home_identity = remote::keyed(&home_pin, "home");
    let worker_identity = remote::keyed(&initial_state.worker_fingerprint, "vps-alpha");
    let server_transport = network.bind(home_identity.clone(), home_addr);
    let client_transport = network.bind(
        worker_identity.clone(),
        SocketAddr::from(([127, 0, 0, 1], 5100)),
    );

    let server_home = Arc::clone(&shared_home);
    let server_task = tokio::spawn(async move {
        if let Ok(connection) = server_transport.accept().await {
            serve_enrollment_connection(connection, server_home, || Timestamp(1_500)).await;
        }
    });

    let mut conn = client_transport.connect(home_addr, &home_identity).await?;
    let submitted = exchange_wire_request(&mut conn, &EnrollWireRequest::Submit(request)).await?;
    let EnrollmentResponse::Submitted {
        request_id,
        compare_code,
        status,
        ..
    } = submitted
    else {
        return Err("expected submitted response".into());
    };
    assert_eq!(request_id, req_id);
    assert_eq!(compare_code, expected_code);
    assert_eq!(status, EnrollmentStatus::Pending);

    drop(conn);
    server_task.await?;

    let resumed = prepare_or_resume(&worker_dir, &config, Timestamp(2_000))?;
    let PreparedEnrollment::Resumed(mut pending) = resumed else {
        return Err("expected terminal closure resume".into());
    };
    assert_eq!(pending.request_id, req_id);
    assert_eq!(pending.compare_code, expected_code);
    assert_eq!(pending.phase, EnrollmentPhase::Pending);

    {
        let mut guard = shared_home.lock().map_err(|_| "lock poisoned")?;
        assert_eq!(guard.confirms(&worker_identity), Err(Refusal::NotEnrolled));

        let pre_claim = build_retrieval(
            &worker_dir,
            &pending,
            EnrollmentRetrievalOp::Claim,
            "keyed",
            Timestamp(2_500),
        )?;
        assert_eq!(
            guard.retrieve_enrollment(&pre_claim, Timestamp(2_500)),
            Err(EnrollmentError::NotApproved)
        );

        let listed = guard.list_enrollments(Timestamp(2_600))?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].request_id, req_id);
        assert_eq!(listed[0].compare_code, expected_code);
        assert_eq!(listed[0].device_name, "vps-alpha");

        let chosen_profile = WorkerProfile::explicit_only_worker();
        let approved = guard.approve_enrollment(
            &EnrollmentApproval {
                request_id: req_id.clone(),
                worker_fingerprint: pending.worker_fingerprint.clone(),
                compare_code: format!(" {} ", expected_code.to_lowercase()),
                role: Role::Worker,
                profile: chosen_profile.clone(),
                approver_device: "owner-macbook".to_owned(),
            },
            Timestamp(3_000),
        )?;
        assert_eq!(approved.status, EnrollmentStatus::Approved);
        assert_eq!(approved.approved_profile, Some(chosen_profile));
    }

    drop(shared_home);
    let mut restarted_home = reopen_coordinator(temp.path(), &home_pin, home_addr)?;
    verify_claimed_pairing(
        &worker_dir,
        &mut pending,
        &worker_identity,
        &mut restarted_home,
    )
}

#[tokio::test]
async fn keyed_tls_gate_carries_signed_enrollment_exchange()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let (home, home_pin, _) = home_coordinator(temp.path())?;
    let home_key = remote::device_key(&temp.path().join("home"))?;
    let worker_dir = temp.path().join("tls-worker");
    fs::create_dir_all(&worker_dir)?;
    let worker_key = remote::device_key(&worker_dir)?;
    let worker_pin = worker_key.fingerprint()?;

    let home_identity = remote::keyed(&home_pin, "home");
    let worker_identity = remote::keyed(&worker_pin, "vps-tls");

    let home_roster = Roster::default();
    home_roster.trust(worker_pin.clone(), worker_identity.clone());
    let worker_roster = Roster::default();
    worker_roster.trust(home_pin.clone(), home_identity.clone());

    let home_transport = KeyedTransport::bind(
        Direct,
        home_identity.clone(),
        home_key,
        home_roster,
        SocketAddr::from(([127, 0, 0, 1], 0)),
    )
    .await?;
    let bound = home_transport.local_address();
    let worker_transport = KeyedTransport::bind(
        Direct,
        worker_identity,
        worker_key,
        worker_roster,
        SocketAddr::from(([127, 0, 0, 1], 0)),
    )
    .await?;

    let shared_home = Arc::new(Mutex::new(home));
    let server_home = Arc::clone(&shared_home);
    let server = tokio::spawn(async move {
        if let Ok(connection) = home_transport.accept().await {
            serve_enrollment_connection(connection, server_home, || Timestamp(10_000)).await;
        }
    });

    let config = PrepareConfig::worker_default("vps-tls".to_owned(), home_pin, vec![bound]);
    let PreparedEnrollment::Created { request, state } =
        prepare_or_resume(&worker_dir, &config, Timestamp(10_000))?
    else {
        return Err("expected created enrollment".into());
    };
    let mut conn = worker_transport.connect(bound, &home_identity).await?;
    let submitted = exchange_wire_request(&mut conn, &EnrollWireRequest::Submit(request)).await?;
    assert!(matches!(
        submitted,
        EnrollmentResponse::Submitted {
            status: EnrollmentStatus::Pending,
            ..
        }
    ));

    let poll = build_retrieval(
        &worker_dir,
        &state,
        EnrollmentRetrievalOp::Status,
        "keyed",
        Timestamp(10_100),
    )?;
    let polled =
        exchange_wire_request(&mut conn, &EnrollWireRequest::Retrieve(Box::new(poll))).await?;
    assert!(matches!(
        polled,
        EnrollmentResponse::Status {
            status: EnrollmentStatus::Pending,
            ..
        }
    ));

    drop(conn);
    server.await?;
    Ok(())
}

#[test]
fn rejects_replay_tampering_expiry_revocation_and_stale_authority()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let (mut home, home_pin, home_addr) = home_coordinator(temp.path())?;
    let worker_dir = temp.path().join("worker-refusal");
    let config = PrepareConfig {
        device_name: "vps-refusal".to_owned(),
        home_fingerprint: home_pin.clone(),
        home_addresses: vec![home_addr],
        tailnet_id: "keyed".to_owned(),
        requested_role: Role::Worker,
        requested_profile: WorkerProfile::standard_worker(),
        ttl_ms: 5_000,
    };
    let PreparedEnrollment::Created {
        state: pending,
        mut request,
    } = prepare_or_resume(&worker_dir, &config, Timestamp(1_000))?
    else {
        return Err("expected created".into());
    };

    let mut tampered = (*request).clone();
    tampered.worker.device_name = "spoofed-box".to_owned();
    assert_eq!(
        home.submit_enrollment(&tampered, Timestamp(1_000)),
        Err(EnrollmentError::InvalidSignature)
    );

    request.home_fingerprint = "wrong-home".to_owned();
    assert_eq!(
        home.submit_enrollment(&request, Timestamp(1_000)),
        Err(EnrollmentError::WrongHome)
    );
    request.home_fingerprint = home_pin.clone();

    home.submit_enrollment(&request, Timestamp(1_000))?;
    assert_eq!(
        home.submit_enrollment(&request, Timestamp(1_000)),
        Err(EnrollmentError::DuplicateRequest)
    );

    let poll = build_retrieval(
        &worker_dir,
        &pending,
        EnrollmentRetrievalOp::Status,
        "keyed",
        Timestamp(1_500),
    )?;
    let first = handle_wire_request(
        &mut home,
        EnrollWireRequest::Retrieve(Box::new(poll.clone())),
        Timestamp(1_500),
    );
    assert!(matches!(first, super::EnrollWireReply::Ok(_)));
    let replayed = handle_wire_request(
        &mut home,
        EnrollWireRequest::Retrieve(Box::new(poll)),
        Timestamp(1_600),
    );
    assert!(matches!(
        replayed,
        super::EnrollWireReply::Err {
            code: EnrollErrorCode::ReplayDetected,
            ..
        }
    ));

    home.approve_enrollment(
        &EnrollmentApproval {
            request_id: pending.request_id.clone(),
            worker_fingerprint: pending.worker_fingerprint.clone(),
            compare_code: pending.compare_code.clone(),
            role: Role::Worker,
            profile: WorkerProfile::standard_worker(),
            approver_device: "owner-phone".to_owned(),
        },
        Timestamp(2_000),
    )?;

    let expired_claim = build_retrieval(
        &worker_dir,
        &pending,
        EnrollmentRetrievalOp::Claim,
        "keyed",
        Timestamp(6_000),
    )?;
    assert_eq!(
        home.retrieve_enrollment(&expired_claim, Timestamp(6_000)),
        Err(EnrollmentError::Expired)
    );

    home.revoke_enrollment(&pending.request_id, Timestamp(2_500))?;
    let revoked_claim = build_retrieval(
        &worker_dir,
        &pending,
        EnrollmentRetrievalOp::Claim,
        "keyed",
        Timestamp(2_600),
    )?;
    assert_eq!(
        home.retrieve_enrollment(&revoked_claim, Timestamp(2_600)),
        Err(EnrollmentError::Revoked)
    );

    verify_stale_authority_rejection(temp.path(), home_pin, home_addr)
}

#[test]
fn preserves_existing_saved_data_records_across_enrollment()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let (mut home, home_pin, home_addr) = home_coordinator(temp.path())?;
    let existing = Record {
        scope: Scope::Engine,
        key: "remote/desktop/existing-fp".to_owned(),
        updated_at: 42,
        value: serde_json::json!({ "role": "worker" }),
    };
    home.commit_with(None, &[Change::Put(existing.clone())])?;

    let worker_dir = temp.path().join("worker-compat");
    let config = PrepareConfig::worker_default(
        "compat-worker".to_owned(),
        home_pin.clone(),
        vec![home_addr],
    );
    let PreparedEnrollment::Created { request, .. } =
        prepare_or_resume(&worker_dir, &config, Timestamp(1_000))?
    else {
        return Err("expected created".into());
    };
    home.submit_enrollment(&request, Timestamp(1_000))?;
    drop(home);

    let reopened = reopen_coordinator(temp.path(), &home_pin, home_addr)?;
    let records = reopened.records(Scope::Engine)?;
    assert!(records.iter().any(|record| record == &existing));
    assert_eq!(reopened.list_enrollments(Timestamp(1_500))?.len(), 1);
    Ok(())
}

#[test]
fn goat_device_id_single_winner_and_empty_recovery() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let first = device_id(dir.path(), || "11111111-aaaa".to_owned())?;
    assert_eq!(first, "11111111-aaaa");
    assert_eq!(
        fs::read_to_string(dir.path().join(DEVICE_ID_FILE))?,
        "11111111-aaaa\n"
    );
    let again = device_id(dir.path(), || "should-not-replace".to_owned())?;
    assert_eq!(again, first);

    let bom_dir = tempfile::tempdir()?;
    fs::write(bom_dir.path().join(DEVICE_ID_FILE), "\u{feff}abc-123\r\n")?;
    assert_eq!(device_id(bom_dir.path(), || "x".to_owned())?, "abc-123");

    let empty_dir = tempfile::tempdir()?;
    fs::write(empty_dir.path().join(DEVICE_ID_FILE), "\n")?;
    assert_eq!(
        device_id(empty_dir.path(), || "rescued".to_owned())?,
        "rescued"
    );
    fs::write(empty_dir.path().join(DEVICE_ID_FILE), "")?;
    assert_eq!(
        device_id(empty_dir.path(), || "late".to_owned())?,
        "rescued"
    );

    let bad_dir = tempfile::tempdir()?;
    assert!(device_id(bad_dir.path(), || "../escape".to_owned()).is_err());
    Ok(())
}

#[test]
fn public_network_route_guidance_enforces_pinning_and_safe_paths()
-> Result<(), Box<dyn std::error::Error>> {
    let pin = URL_SAFE_NO_PAD.encode(nonce()?);
    let public_direct = RouteCandidate::Direct {
        address: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10)), 4100),
    };
    let assessed_public = assess_route(&public_direct);
    assert!(!assessed_public.allowed);
    assert_eq!(assessed_public.kind, RouteKind::PublicDirect);
    assert_eq!(assessed_public.scope, NetworkScope::Public);
    assert!(assessed_public.guidance.contains("encrypted relay"));

    let unpinned_ssh = RouteCandidate::Ssh {
        server: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10)), 22),
        host_key: String::new(),
    };
    assert!(!assess_route(&unpinned_ssh).allowed);

    let pinned_ssh = RouteCandidate::Ssh {
        server: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10)), 22),
        host_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA".to_owned(),
    };
    assert!(assess_route(&pinned_ssh).allowed);

    let tailscale_v4 = RouteCandidate::Tailscale {
        address: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 1, 2)), 4100),
    };
    assert!(assess_route(&tailscale_v4).allowed);

    let tailscale_v6 = RouteCandidate::Tailscale {
        address: SocketAddr::new(
            IpAddr::V6(Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 1)),
            4100,
        ),
    };
    assert!(assess_route(&tailscale_v6).allowed);

    let insecure_relay = RouteCandidate::EncryptedRelay {
        url: "http://relay.example.com".to_owned(),
    };
    assert!(!assess_route(&insecure_relay).allowed);

    let secure_relay = RouteCandidate::EncryptedRelay {
        url: "wss://relay.example.com".to_owned(),
    };
    assert!(assess_route(&secure_relay).allowed);

    assert_eq!(
        plan_enrollment_routes("not-a-pin", std::slice::from_ref(&secure_relay)),
        Err(RouteGuidanceError::InvalidHomePin)
    );
    assert_eq!(
        plan_enrollment_routes(&pin, &[public_direct.clone(), unpinned_ssh]),
        Err(RouteGuidanceError::NoAllowedRoute)
    );
    let planned = plan_enrollment_routes(&pin, &[public_direct, pinned_ssh, secure_relay])?;
    assert_eq!(planned.iter().filter(|item| item.allowed).count(), 2);

    let fake_err = EnrollFlowError::HomePinMismatch;
    assert_ne!(fake_err.to_string(), "");
    Ok(())
}

#[tokio::test]
async fn keyed_transport_accept_unverified_serves_unattended_enrollment()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let home_dir = temp.path().join("home");
    let worker_dir = temp.path().join("worker");
    fs::create_dir_all(&home_dir)?;
    fs::create_dir_all(&worker_dir)?;

    let home_key = remote::device_key(&home_dir)?;
    let home_pin = home_key.fingerprint()?;
    let home_identity = remote::keyed(&home_pin, "home");
    let server_transport = KeyedTransport::bind(
        Direct,
        home_identity.clone(),
        home_key,
        Roster::default(),
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
    )
    .await?;
    let listen_addr = server_transport.local_address();

    let store = Store::open(&home_dir.join("home.redb"))?;
    let home = Coordinator::restore(home_identity.clone(), listen_addr, store)?;
    let shared_home = Arc::new(Mutex::new(home));
    let server_home = Arc::clone(&shared_home);
    let server_task = tokio::spawn(async move {
        if let Ok(connection) = server_transport.accept_unverified().await {
            serve_enrollment_connection(connection, server_home, || Timestamp(1_500)).await;
        }
    });

    let config =
        PrepareConfig::worker_default("vps-beta".to_owned(), home_pin.clone(), vec![listen_addr]);
    let PreparedEnrollment::Created { state, request } =
        prepare_or_resume(&worker_dir, &config, Timestamp(1_000))?
    else {
        return Err("expected created enrollment".into());
    };

    let worker_key = remote::device_key(&worker_dir)?;
    let worker_pin = worker_key.fingerprint()?;
    let roster = Roster::default();
    roster.trust(home_pin, home_identity.clone());
    let client_transport = KeyedTransport::bind(
        Direct,
        remote::keyed(&worker_pin, "vps-beta"),
        worker_key,
        roster,
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
    )
    .await?;
    let mut conn = client_transport
        .connect(listen_addr, &home_identity)
        .await?;
    let reply = exchange_wire_request(&mut conn, &EnrollWireRequest::Submit(request)).await?;
    match reply {
        EnrollmentResponse::Submitted {
            request_id, status, ..
        } => {
            assert_eq!(request_id, state.request_id);
            assert_eq!(status, EnrollmentStatus::Pending);
        }
        other => return Err(format!("unexpected enrollment reply: {other:?}").into()),
    }
    drop(conn);
    server_task.await?;
    Ok(())
}
