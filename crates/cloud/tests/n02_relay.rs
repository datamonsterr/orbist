use orbist_cloud::*;
use rusqlite::Connection;

type Test = Result<(), Box<dyn std::error::Error>>;

#[derive(Default)]
struct StubPlatform {
    next: u64,
}

impl Platform for StubPlatform {
    fn ensure(&mut self, _: Destination, _: Binding) -> Result<Id, Reason> {
        self.next += 1;
        Id::new(self.next)
    }
}

fn provisioned_service(kind: ProviderKind, instance: u64, plan: &Plan) -> Result<Service, Reason> {
    let mut service = Service::new(Destination {
        kind,
        instance: Id::new(instance)?,
    });
    service.provision(plan, &mut StubPlatform::default())?;
    Ok(service)
}

fn verify_revocation_and_reenrollment(
    registry: &RelayRegistry,
    workspace: Id,
    device: Id,
    identity: DeviceIdentity,
    direct_lease: AllocationLease,
    disabled_policy: &RelayPolicy<'_>,
) -> Test {
    registry.revoke(workspace, device, 2)?;
    assert_eq!(
        registry.enrollment(workspace, device)?.map(|e| e.state),
        Some(EnrollmentState::Revoked { epoch: 2 })
    );
    assert!(registry.active_allocation(workspace, device)?.is_none());
    assert_eq!(registry.release_connector(direct_lease), Err(Reason::Stale));
    assert_eq!(
        registry.allocate_connector(
            AllocationRequest {
                workspace,
                device,
                allocation_id: Id::new(102)?,
                path: RoutePath::Direct {
                    endpoint: "192.168.1.42:47021".into(),
                },
                cursor: Cursor { epoch: 1, seq: 2 },
            },
            disabled_policy,
        ),
        Err(Reason::Denied)
    );

    assert_eq!(registry.enroll(workspace, identity, 3), Err(Reason::Denied));
    let replacement_key = RelayPeerKey::generate();
    let replacement_identity = replacement_key.identity(device);
    assert_eq!(
        registry.enroll(workspace, replacement_identity, 2),
        Err(Reason::Denied)
    );
    let reenrolled = registry.enroll(workspace, replacement_identity, 3)?;
    assert_eq!(reenrolled.state, EnrollmentState::Active);
    assert_eq!(registry.release_connector(direct_lease), Err(Reason::Stale));
    Ok(())
}

#[test]
fn separation_of_enrollment_availability_allocation_and_revocation() -> Test {
    let registry = RelayRegistry::memory()?;
    let workspace = Id::new(1)?;
    let device = Id::new(10)?;
    let peer_key = RelayPeerKey::generate();
    let identity = peer_key.identity(device);

    let enrolled = registry.enroll(workspace, identity, 1)?;
    assert_eq!(enrolled.state, EnrollmentState::Active);

    let managed_dest = Destination {
        kind: ProviderKind::OrbistManaged,
        instance: Id::new(2)?,
    };
    let mut routes = Routes::default();
    routes.set_relay(managed_dest);

    let mut fair_use_plan = Plan::free();
    fair_use_plan.relay_remaining = Some(0);
    let throttled = provisioned_service(ProviderKind::OrbistManaged, 2, &fair_use_plan)?;
    let providers: [&dyn Provider; 1] = [&throttled];

    let throttled_policy = RelayPolicy {
        enabled: true,
        routes: &routes,
        providers: &providers,
    };
    assert_eq!(
        evaluate_relay_availability(&throttled_policy),
        RelayAvailability::Unavailable {
            destination: managed_dest,
            reason: Reason::FairUse,
        }
    );
    assert_eq!(
        registry.allocate_connector(
            AllocationRequest {
                workspace,
                device,
                allocation_id: Id::new(100)?,
                path: RoutePath::Relayed {
                    destination: managed_dest,
                },
                cursor: Cursor { epoch: 1, seq: 0 },
            },
            &throttled_policy,
        ),
        Err(Reason::FairUse)
    );
    assert_eq!(
        registry.enrollment(workspace, device)?.map(|e| e.state),
        Some(EnrollmentState::Active)
    );

    let disabled_policy = RelayPolicy {
        enabled: false,
        routes: &routes,
        providers: &[],
    };
    assert_eq!(
        evaluate_relay_availability(&disabled_policy),
        RelayAvailability::Disabled
    );
    let direct_outcome = registry.allocate_connector(
        AllocationRequest {
            workspace,
            device,
            allocation_id: Id::new(101)?,
            path: RoutePath::Direct {
                endpoint: "192.168.1.42:47021".into(),
            },
            cursor: Cursor { epoch: 1, seq: 1 },
        },
        &disabled_policy,
    )?;
    assert!(direct_outcome.replaced.is_none());
    let direct_lease = direct_outcome.allocation.lease();
    verify_revocation_and_reenrollment(
        &registry,
        workspace,
        device,
        identity,
        direct_lease,
        &disabled_policy,
    )
}

#[test]
fn late_cleanup_is_fenced_after_allocation_replacement() -> Test {
    let registry = RelayRegistry::memory()?;
    let workspace = Id::new(1)?;
    let device = Id::new(20)?;
    let peer_key = RelayPeerKey::generate();
    registry.enroll(workspace, peer_key.identity(device), 1)?;

    let relay_dest = Destination {
        kind: ProviderKind::OrbistManaged,
        instance: Id::new(5)?,
    };
    let mut routes = Routes::default();
    routes.set_relay(relay_dest);
    let managed = provisioned_service(ProviderKind::OrbistManaged, 5, &Plan::free())?;
    let providers: [&dyn Provider; 1] = [&managed];
    let policy = RelayPolicy {
        enabled: true,
        routes: &routes,
        providers: &providers,
    };

    let first = registry.allocate_connector(
        AllocationRequest {
            workspace,
            device,
            allocation_id: Id::new(201)?,
            path: RoutePath::Relayed {
                destination: relay_dest,
            },
            cursor: Cursor { epoch: 1, seq: 5 },
        },
        &policy,
    )?;
    assert!(first.replaced.is_none());
    let first_lease = first.allocation.lease();

    let second = registry.allocate_connector(
        AllocationRequest {
            workspace,
            device,
            allocation_id: Id::new(202)?,
            path: RoutePath::Relayed {
                destination: relay_dest,
            },
            cursor: Cursor { epoch: 1, seq: 6 },
        },
        &policy,
    )?;
    assert_eq!(second.replaced, Some(first_lease));
    assert!(second.allocation.generation > first.allocation.generation);
    let second_lease = second.allocation.lease();

    assert_eq!(registry.release_connector(first_lease), Err(Reason::Stale));
    assert_eq!(
        registry.active_allocation(workspace, device)?,
        Some(second.allocation.clone())
    );

    registry.release_connector(second_lease)?;
    assert!(registry.active_allocation(workspace, device)?.is_none());
    assert_eq!(registry.release_connector(second_lease), Err(Reason::Stale));

    let third = registry.allocate_connector(
        AllocationRequest {
            workspace,
            device,
            allocation_id: Id::new(203)?,
            path: RoutePath::Direct {
                endpoint: "10.0.0.8:47021".into(),
            },
            cursor: Cursor { epoch: 1, seq: 6 },
        },
        &policy,
    )?;
    assert!(third.allocation.generation > second.allocation.generation);
    assert_eq!(registry.release_connector(first_lease), Err(Reason::Stale));
    assert_eq!(registry.release_connector(second_lease), Err(Reason::Stale));
    Ok(())
}

fn verify_cursor_and_stale_commit(
    registry: &RelayRegistry,
    workspace: Id,
    device: Id,
    identity: DeviceIdentity,
    upgraded_lease: AllocationLease,
    relay_dest: Destination,
    policy: &RelayPolicy<'_>,
) -> Test {
    let mut tracker = CursorTracker::default();
    assert_eq!(
        tracker.accept(workspace, device, Cursor { epoch: 2, seq: 11 }),
        CursorDecision::Deliver
    );
    assert_eq!(
        tracker.accept(workspace, device, Cursor { epoch: 2, seq: 11 }),
        CursorDecision::Duplicate
    );
    assert_eq!(
        tracker.accept(workspace, device, Cursor { epoch: 1, seq: 99 }),
        CursorDecision::Stale
    );
    assert_eq!(
        tracker.accept(workspace, device, Cursor { epoch: 2, seq: 12 }),
        CursorDecision::Deliver
    );

    let stale_candidate = registry.prepare_upgrade(
        upgraded_lease,
        RoutePath::Relayed {
            destination: relay_dest,
        },
        identity,
        Cursor { epoch: 2, seq: 12 },
        policy,
    )?;
    let replacement = registry.allocate_connector(
        AllocationRequest {
            workspace,
            device,
            allocation_id: Id::new(303)?,
            path: RoutePath::Direct {
                endpoint: "100.64.0.9:47021".into(),
            },
            cursor: Cursor { epoch: 2, seq: 12 },
        },
        policy,
    )?;
    assert_eq!(
        registry.commit_upgrade(stale_candidate, Id::new(304)?, policy),
        Err(Reason::Stale)
    );
    assert_eq!(
        registry.active_allocation(workspace, device)?,
        Some(replacement.allocation)
    );
    Ok(())
}

#[test]
fn generation_fenced_upgrade_preserves_delivery_and_rejects_stale_commit() -> Test {
    let registry = RelayRegistry::memory()?;
    let workspace = Id::new(1)?;
    let device = Id::new(30)?;
    let peer_key = RelayPeerKey::generate();
    let identity = peer_key.identity(device);
    let impostor_key = RelayPeerKey::generate();
    let impostor_identity = impostor_key.identity(device);
    registry.enroll(workspace, identity, 1)?;

    let relay_dest = Destination {
        kind: ProviderKind::Cloudflare,
        instance: Id::new(7)?,
    };
    let mut routes = Routes::default();
    routes.set_relay(relay_dest);
    let relay_provider = provisioned_service(ProviderKind::Cloudflare, 7, &Plan::free())?;
    let providers: [&dyn Provider; 1] = [&relay_provider];
    let policy = RelayPolicy {
        enabled: true,
        routes: &routes,
        providers: &providers,
    };

    let relayed = registry.allocate_connector(
        AllocationRequest {
            workspace,
            device,
            allocation_id: Id::new(301)?,
            path: RoutePath::Relayed {
                destination: relay_dest,
            },
            cursor: Cursor { epoch: 2, seq: 10 },
        },
        &policy,
    )?;
    let relayed_lease = relayed.allocation.lease();

    assert_eq!(
        registry.prepare_upgrade(
            relayed_lease,
            RoutePath::Direct {
                endpoint: "192.168.10.5:47021".into(),
            },
            impostor_identity,
            Cursor { epoch: 2, seq: 10 },
            &policy,
        ),
        Err(Reason::Denied)
    );

    assert_eq!(
        registry.prepare_upgrade(
            relayed_lease,
            RoutePath::Direct {
                endpoint: "192.168.10.5:47021".into(),
            },
            identity,
            Cursor { epoch: 2, seq: 9 },
            &policy,
        ),
        Err(Reason::Stale)
    );

    let candidate = registry.prepare_upgrade(
        relayed_lease,
        RoutePath::Direct {
            endpoint: "192.168.10.5:47021".into(),
        },
        identity,
        Cursor { epoch: 2, seq: 10 },
        &policy,
    )?;

    let advanced = registry.advance_cursor(relayed_lease, Cursor { epoch: 2, seq: 11 })?;
    assert_eq!(advanced, Cursor { epoch: 2, seq: 11 });

    let upgraded = registry.commit_upgrade(candidate, Id::new(302)?, &policy)?;
    assert_eq!(
        upgraded.path,
        RoutePath::Direct {
            endpoint: "192.168.10.5:47021".into(),
        }
    );
    assert_eq!(upgraded.cursor, Cursor { epoch: 2, seq: 11 });
    assert!(upgraded.generation > relayed.allocation.generation);
    assert_eq!(
        registry.release_connector(relayed_lease),
        Err(Reason::Stale)
    );
    verify_cursor_and_stale_commit(
        &registry,
        workspace,
        device,
        identity,
        upgraded.lease(),
        relay_dest,
        &policy,
    )
}

fn verify_reply_and_tamper_checks(
    registry: &RelayRegistry,
    passthrough: &mut RelayPassthrough,
    workspace: Id,
    coord: (&RelayPeerKey, AllocationLease),
    worker: (&RelayPeerKey, AllocationLease),
    received: &SealedRelayFrame,
    policy: &RelayPolicy<'_>,
) -> Test {
    let (coordinator_key, coord_lease) = coord;
    let (worker_key, worker_lease) = worker;
    let coordinator_id = coord_lease.device;
    let worker_id = worker_lease.device;
    let coordinator_ident = coordinator_key.identity(coordinator_id);
    let worker_ident = worker_key.identity(worker_id);

    let output = RelayMessage {
        kind: RelayPayloadKind::Output,
        cursor: Cursor { epoch: 1, seq: 2 },
        payload: b"stream-output-chunk".to_vec(),
    };
    let sealed_output = worker_key.seal_for(workspace, worker_id, coordinator_ident, 7, &output)?;
    let subscription = RelayMessage {
        kind: RelayPayloadKind::Subscription,
        cursor: Cursor { epoch: 1, seq: 3 },
        payload: b"subscribe:cards:after=1:2".to_vec(),
    };
    let sealed_sub =
        worker_key.seal_for(workspace, worker_id, coordinator_ident, 7, &subscription)?;
    passthrough.forward(registry, worker_lease, sealed_output, policy)?;
    passthrough.forward(registry, worker_lease, sealed_sub, policy)?;
    let reply_frames = passthrough.drain(registry, coord_lease)?;
    assert_eq!(reply_frames.len(), 2);
    assert_eq!(
        coordinator_key.open_from(coordinator_id, worker_ident, &reply_frames[0])?,
        output
    );
    assert_eq!(
        coordinator_key.open_from(coordinator_id, worker_ident, &reply_frames[1])?,
        subscription
    );

    let mut tampered = received.clone();
    tampered.cursor.seq = 99;
    assert_eq!(
        worker_key.open_from(worker_id, coordinator_ident, &tampered),
        Err(Reason::Denied)
    );
    let mut flipped = received.clone();
    if let Some(last) = flipped.ciphertext.last_mut() {
        *last ^= 0x01;
    }
    assert_eq!(
        worker_key.open_from(worker_id, coordinator_ident, &flipped),
        Err(Reason::Denied)
    );
    Ok(())
}

fn verify_authorization_denials(
    registry: &RelayRegistry,
    passthrough: &mut RelayPassthrough,
    leases: (AllocationLease, AllocationLease),
    outsider_id: Id,
    sealed: SealedRelayFrame,
    alternate_relay: Destination,
    policy: &RelayPolicy<'_>,
) -> Test {
    let (coord_lease, worker_lease) = leases;
    let workspace = coord_lease.workspace;
    let mut switched_routes = policy.routes.clone();
    switched_routes.set_relay(alternate_relay);
    let switched_policy = RelayPolicy {
        enabled: true,
        routes: &switched_routes,
        providers: policy.providers,
    };
    assert_eq!(
        passthrough.forward(registry, coord_lease, sealed.clone(), &switched_policy),
        Err(Reason::Denied)
    );

    let local_routes = Routes::default();
    let local = Service::default();
    let local_providers: [&dyn Provider; 1] = [&local];
    let local_policy = RelayPolicy {
        enabled: true,
        routes: &local_routes,
        providers: &local_providers,
    };
    assert_eq!(
        evaluate_relay_availability(&local_policy),
        RelayAvailability::Unavailable {
            destination: Destination::default(),
            reason: Reason::Unsupported,
        }
    );

    let unauthorized = SealedRelayFrame {
        workspace,
        from: coord_lease.device,
        to: outsider_id,
        session_id: 9,
        cursor: Cursor { epoch: 1, seq: 2 },
        ciphertext: sealed.ciphertext.clone(),
    };
    assert_eq!(
        passthrough.forward(registry, coord_lease, unauthorized, policy),
        Err(Reason::Denied)
    );

    registry.revoke(workspace, worker_lease.device, 2)?;
    assert_eq!(
        passthrough.forward(registry, coord_lease, sealed, policy),
        Err(Reason::Denied)
    );
    assert_eq!(
        passthrough.drain(registry, worker_lease),
        Err(Reason::Denied)
    );
    Ok(())
}

fn allocate_relayed(
    registry: &RelayRegistry,
    workspace: Id,
    device: Id,
    allocation_id: u64,
    destination: Destination,
    policy: &RelayPolicy<'_>,
) -> Result<AllocationLease, Box<dyn std::error::Error>> {
    Ok(registry
        .allocate_connector(
            AllocationRequest {
                workspace,
                device,
                allocation_id: Id::new(allocation_id)?,
                path: RoutePath::Relayed { destination },
                cursor: Cursor { epoch: 1, seq: 0 },
            },
            policy,
        )?
        .allocation
        .lease())
}

#[test]
fn e2e_encrypted_relay_passthrough_and_authorization_denials() -> Test {
    let registry = RelayRegistry::memory()?;
    let workspace = Id::new(1)?;
    let coordinator_id = Id::new(1)?;
    let worker_id = Id::new(2)?;
    let outsider_id = Id::new(3)?;

    let coordinator_key = RelayPeerKey::generate();
    let worker_key = RelayPeerKey::generate();
    let outsider_key = RelayPeerKey::generate();
    let coordinator_ident = coordinator_key.identity(coordinator_id);
    let worker_ident = worker_key.identity(worker_id);

    registry.enroll(workspace, coordinator_ident, 1)?;
    registry.enroll(workspace, worker_ident, 1)?;

    let primary_relay = Destination {
        kind: ProviderKind::OrbistManaged,
        instance: Id::new(11)?,
    };
    let alternate_relay = Destination {
        kind: ProviderKind::Cloudflare,
        instance: Id::new(12)?,
    };
    let mut routes = Routes::default();
    routes.set_relay(primary_relay);

    let managed = provisioned_service(ProviderKind::OrbistManaged, 11, &Plan::free())?;
    let cloudflare = provisioned_service(ProviderKind::Cloudflare, 12, &Plan::free())?;
    let providers: [&dyn Provider; 2] = [&managed, &cloudflare];
    let policy = RelayPolicy {
        enabled: true,
        routes: &routes,
        providers: &providers,
    };

    let coord_lease = allocate_relayed(
        &registry,
        workspace,
        coordinator_id,
        401,
        primary_relay,
        &policy,
    )?;

    let mut passthrough = RelayPassthrough::new();
    let secret_payload = b"run-provider-command:secret-token-never-visible-to-relay".to_vec();
    let command = RelayMessage {
        kind: RelayPayloadKind::Command,
        cursor: Cursor { epoch: 1, seq: 1 },
        payload: secret_payload.clone(),
    };
    let sealed = coordinator_key.seal_for(workspace, coordinator_id, worker_ident, 7, &command)?;

    assert!(
        !sealed
            .ciphertext
            .windows(secret_payload.len())
            .any(|w| w == secret_payload.as_slice())
    );
    assert_eq!(
        outsider_key.open_from(worker_id, coordinator_ident, &sealed),
        Err(Reason::Locked)
    );
    assert_eq!(
        passthrough.forward(&registry, coord_lease, sealed.clone(), &policy),
        Err(Reason::Offline)
    );

    let worker_lease =
        allocate_relayed(&registry, workspace, worker_id, 402, primary_relay, &policy)?;

    let disabled_policy = RelayPolicy {
        enabled: false,
        routes: &routes,
        providers: &providers,
    };
    assert_eq!(
        passthrough.forward(&registry, coord_lease, sealed.clone(), &disabled_policy),
        Err(Reason::Denied)
    );

    passthrough.forward(&registry, coord_lease, sealed.clone(), &policy)?;
    assert_eq!(passthrough.pending_count(workspace, worker_id), 1);

    let received = passthrough.drain(&registry, worker_lease)?;
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].ciphertext, sealed.ciphertext);
    let opened = worker_key.open_from(worker_id, coordinator_ident, &received[0])?;
    assert_eq!(opened, command);
    verify_reply_and_tamper_checks(
        &registry,
        &mut passthrough,
        workspace,
        (&coordinator_key, coord_lease),
        (&worker_key, worker_lease),
        &received[0],
        &policy,
    )?;
    verify_authorization_denials(
        &registry,
        &mut passthrough,
        (coord_lease, worker_lease),
        outsider_id,
        sealed,
        alternate_relay,
        &policy,
    )
}

#[test]
fn changing_relay_preserves_independent_backup_storage_and_voting_settings() -> Test {
    let storage_dest = Destination {
        kind: ProviderKind::Docker,
        instance: Id::new(1)?,
    };
    let backup_dest = Destination {
        kind: ProviderKind::Cloudflare,
        instance: Id::new(2)?,
    };
    let voting_dest = Destination {
        kind: ProviderKind::OrbistManaged,
        instance: Id::new(3)?,
    };
    let relay_a = Destination {
        kind: ProviderKind::OrbistManaged,
        instance: Id::new(4)?,
    };
    let relay_b = Destination {
        kind: ProviderKind::Cloudflare,
        instance: Id::new(5)?,
    };

    let docker = provisioned_service(ProviderKind::Docker, 1, &Plan::free())?;
    let cf_backup = provisioned_service(ProviderKind::Cloudflare, 2, &Plan::free())?;
    let managed_witness = provisioned_service(ProviderKind::OrbistManaged, 3, &Plan::free())?;
    let managed_relay = provisioned_service(ProviderKind::OrbistManaged, 4, &Plan::free())?;
    let cf_relay = provisioned_service(ProviderKind::Cloudflare, 5, &Plan::free())?;
    let providers: [&dyn Provider; 5] = [
        &docker,
        &cf_backup,
        &managed_witness,
        &managed_relay,
        &cf_relay,
    ];

    let mut routes = Routes {
        primary: storage_dest,
        ..Routes::default()
    };
    routes.overrides.insert(Capability::Backup, backup_dest);
    routes.overrides.insert(Capability::Witness, voting_dest);
    routes.set_relay(relay_a);

    assert_eq!(routes.relay_destination(), relay_a);
    assert_eq!(
        routes.resolve(Capability::Sync, &providers).destination,
        storage_dest
    );
    assert_eq!(
        routes.resolve(Capability::History, &providers).destination,
        storage_dest
    );
    assert_eq!(
        routes.resolve(Capability::Backup, &providers).destination,
        backup_dest
    );
    assert_eq!(
        routes.resolve(Capability::Witness, &providers).destination,
        voting_dest
    );

    routes.set_relay(relay_b);
    assert_eq!(routes.relay_destination(), relay_b);
    assert_eq!(
        routes.resolve(Capability::Relay, &providers).destination,
        relay_b
    );
    assert_eq!(
        routes.resolve(Capability::Sync, &providers).destination,
        storage_dest
    );
    assert_eq!(
        routes.resolve(Capability::History, &providers).destination,
        storage_dest
    );
    assert_eq!(
        routes.resolve(Capability::Backup, &providers).destination,
        backup_dest
    );
    assert_eq!(
        routes.resolve(Capability::Witness, &providers).destination,
        voting_dest
    );

    routes.clear_relay();
    assert_eq!(routes.relay_destination(), storage_dest);
    assert!(routes.resolve(Capability::Relay, &providers).inherited);
    assert_eq!(
        routes.resolve(Capability::Sync, &providers).destination,
        storage_dest
    );
    assert_eq!(
        routes.resolve(Capability::Backup, &providers).destination,
        backup_dest
    );
    assert_eq!(
        routes.resolve(Capability::Witness, &providers).destination,
        voting_dest
    );
    Ok(())
}

#[test]
fn relay_registry_persists_across_restart_and_rejects_future_schema() -> Test {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("relay.sqlite");
    let workspace = Id::new(1)?;
    let device_a = Id::new(50)?;
    let device_b = Id::new(51)?;
    let key_a = RelayPeerKey::generate();
    let key_b = RelayPeerKey::generate();

    let relay_dest = Destination {
        kind: ProviderKind::OrbistManaged,
        instance: Id::new(9)?,
    };
    let mut routes = Routes::default();
    routes.set_relay(relay_dest);
    let managed = provisioned_service(ProviderKind::OrbistManaged, 9, &Plan::free())?;
    let providers: [&dyn Provider; 1] = [&managed];
    let policy = RelayPolicy {
        enabled: true,
        routes: &routes,
        providers: &providers,
    };

    let (stale_lease, active_lease) = {
        let registry = RelayRegistry::open(&path)?;
        registry.enroll(workspace, key_a.identity(device_a), 1)?;
        registry.enroll(workspace, key_b.identity(device_b), 1)?;
        let first = registry.allocate_connector(
            AllocationRequest {
                workspace,
                device: device_a,
                allocation_id: Id::new(501)?,
                path: RoutePath::Relayed {
                    destination: relay_dest,
                },
                cursor: Cursor { epoch: 1, seq: 3 },
            },
            &policy,
        )?;
        let second = registry.allocate_connector(
            AllocationRequest {
                workspace,
                device: device_a,
                allocation_id: Id::new(502)?,
                path: RoutePath::Relayed {
                    destination: relay_dest,
                },
                cursor: Cursor { epoch: 1, seq: 4 },
            },
            &policy,
        )?;
        registry.revoke(workspace, device_b, 2)?;
        (first.allocation.lease(), second.allocation.lease())
    };

    let reopened = RelayRegistry::open(&path)?;
    assert_eq!(
        reopened.enrollment(workspace, device_a)?.map(|e| e.state),
        Some(EnrollmentState::Active)
    );
    assert_eq!(
        reopened.enrollment(workspace, device_b)?.map(|e| e.state),
        Some(EnrollmentState::Revoked { epoch: 2 })
    );
    assert_eq!(reopened.release_connector(stale_lease), Err(Reason::Stale));
    let current = reopened
        .active_allocation(workspace, device_a)?
        .ok_or(Reason::Unavailable)?;
    assert_eq!(current.lease(), active_lease);
    assert_eq!(current.cursor, Cursor { epoch: 1, seq: 4 });
    drop(reopened);

    let db = Connection::open(&path)?;
    db.execute_batch("PRAGMA user_version=2;")?;
    drop(db);
    assert!(matches!(
        RelayRegistry::open(&path),
        Err(Reason::Incompatible)
    ));
    Ok(())
}
