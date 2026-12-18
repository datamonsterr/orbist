use super::{Id, Runtime};
use orbist_cloud::{
    self as cloud, AllocationLease, AllocationOutcome, AllocationRequest, ConnectorAllocation,
    Cursor, CursorDecision, DeviceIdentity, Enrollment, Provider, Reason, RelayAvailability,
    RelayPolicy, RoutePath, Routes, SealedRelayFrame, UpgradeCandidate,
    evaluate_relay_availability,
};

impl Runtime {
    fn provider_refs(&self) -> Vec<&dyn Provider> {
        orbist_trace::skip!("Collects provider references for a policy and records nothing");
        self.providers
            .iter()
            .map(|(service, _)| service as &dyn Provider)
            .collect()
    }

    fn relay_registry(&self) -> std::result::Result<&cloud::RelayRegistry, Reason> {
        orbist_trace::skip!("Opens the registry handle and records nothing");
        self.relay_registry.as_ref().ok_or(Reason::Unavailable)
    }

    #[must_use]
    pub fn relay_availability(&self, routes: &Routes, enabled: bool) -> RelayAvailability {
        orbist_trace::skip!("Reads relay availability for display");
        let providers = self.provider_refs();
        let policy = RelayPolicy {
            enabled,
            routes,
            providers: &providers,
        };
        evaluate_relay_availability(&policy)
    }

    pub fn enroll_relay_device(
        &self,
        workspace: Id,
        identity: DeviceIdentity,
        epoch: u64,
    ) -> std::result::Result<Enrollment, Reason> {
        orbist_trace::event!("relay.device_enrolled", "epoch": epoch);
        self.relay_registry()?.enroll(workspace, identity, epoch)
    }

    pub fn allocate_relay_connector(
        &self,
        request: AllocationRequest,
        routes: &Routes,
        enabled: bool,
    ) -> std::result::Result<AllocationOutcome, Reason> {
        orbist_trace::event!("relay.connector_requested", "enabled": enabled);
        let providers = self.provider_refs();
        let policy = RelayPolicy {
            enabled,
            routes,
            providers: &providers,
        };
        self.relay_registry()?.allocate_connector(request, &policy)
    }

    pub fn prepare_relay_upgrade(
        &self,
        lease: AllocationLease,
        target_path: RoutePath,
        observed_identity: DeviceIdentity,
        resume_cursor: Cursor,
        routes: &Routes,
        enabled: bool,
    ) -> std::result::Result<UpgradeCandidate, Reason> {
        orbist_trace::event!("relay.upgrade_prepared", "enabled": enabled);
        let providers = self.provider_refs();
        let policy = RelayPolicy {
            enabled,
            routes,
            providers: &providers,
        };
        self.relay_registry()?.prepare_upgrade(
            lease,
            target_path,
            observed_identity,
            resume_cursor,
            &policy,
        )
    }

    pub fn commit_relay_upgrade(
        &self,
        candidate: UpgradeCandidate,
        next_allocation_id: Id,
        routes: &Routes,
        enabled: bool,
    ) -> std::result::Result<ConnectorAllocation, Reason> {
        orbist_trace::event!("relay.upgrade_committed", "enabled": enabled);
        let providers = self.provider_refs();
        let policy = RelayPolicy {
            enabled,
            routes,
            providers: &providers,
        };
        self.relay_registry()?
            .commit_upgrade(candidate, next_allocation_id, &policy)
    }

    pub fn release_relay_connector(
        &self,
        lease: AllocationLease,
    ) -> std::result::Result<(), Reason> {
        orbist_trace::event!("relay.connector_released");
        self.relay_registry()?.release_connector(lease)
    }

    pub fn forward_relay_frame(
        &mut self,
        sender_lease: AllocationLease,
        frame: SealedRelayFrame,
        routes: &Routes,
        enabled: bool,
    ) -> std::result::Result<(), Reason> {
        orbist_trace::skip!("Per-frame forwarding on the relay hot path");
        let providers: Vec<&dyn Provider> = self
            .providers
            .iter()
            .map(|(service, _)| service as &dyn Provider)
            .collect();
        let policy = RelayPolicy {
            enabled,
            routes,
            providers: &providers,
        };
        let registry = self.relay_registry.as_ref().ok_or(Reason::Unavailable)?;
        self.relay_passthrough
            .forward(registry, sender_lease, frame, &policy)
    }

    pub fn drain_relay_frames(
        &mut self,
        receiver_lease: AllocationLease,
    ) -> std::result::Result<Vec<SealedRelayFrame>, Reason> {
        orbist_trace::skip!("Per-poll frame drain on the relay hot path");
        let registry = self.relay_registry.as_ref().ok_or(Reason::Unavailable)?;
        self.relay_passthrough.drain(registry, receiver_lease)
    }

    pub fn accept_relay_cursor(
        &mut self,
        workspace: Id,
        peer: Id,
        cursor: Cursor,
    ) -> CursorDecision {
        orbist_trace::event!("relay.cursor_accepted");
        self.relay_cursors.accept(workspace, peer, cursor)
    }

    pub(super) fn revoke_relay_device(&mut self, workspace: Id, device: Id, epoch: u64) {
        orbist_trace::event!("relay.device_revoked", "epoch": epoch);
        if let Some(registry) = &self.relay_registry
            && let Err(error) = registry.revoke(workspace, device, epoch.max(1))
        {
            orbist_trace::err!("relay revoke: {error}");
        }
        self.relay_passthrough.drop_for_device(workspace, device);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbist_cloud::{
        Binding, Destination, Plan, Platform, ProviderKind, RelayMessage, RelayPayloadKind,
        RelayPeerKey, RelayRegistry, Service, Store,
    };

    #[derive(Default)]
    struct StubPlatform {
        next: u64,
    }

    impl Platform for StubPlatform {
        fn ensure(&mut self, _: Destination, _: Binding) -> std::result::Result<Id, Reason> {
            self.next += 1;
            Id::new(self.next)
        }
    }

    #[test]
    fn runtime_wires_relay_registry_passthrough_cursor_and_revocation()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let workspace = Id::new(1)?;
        let alice_id = Id::new(10)?;
        let bob_id = Id::new(20)?;
        let dest = Destination {
            kind: ProviderKind::OrbistManaged,
            instance: Id::new(2)?,
        };
        let mut service = Service::new(dest);
        service.provision(&Plan::free(), &mut StubPlatform::default())?;
        let store = Store::create(&dir.path().join("managed.store"), dest, workspace)?;
        let mut runtime = Runtime {
            providers: vec![(service, store)],
            relay_registry: Some(RelayRegistry::memory()?),
            ..Runtime::default()
        };
        let mut routes = Routes::default();
        routes.set_relay(dest);
        assert!(matches!(
            runtime.relay_availability(&routes, true),
            RelayAvailability::Available { .. }
        ));
        assert_eq!(
            runtime.relay_availability(&routes, false),
            RelayAvailability::Disabled
        );

        let alice_key = RelayPeerKey::generate();
        let bob_key = RelayPeerKey::generate();
        let alice = alice_key.identity(alice_id);
        let bob = bob_key.identity(bob_id);
        runtime.enroll_relay_device(workspace, alice, 1)?;
        runtime.enroll_relay_device(workspace, bob, 1)?;

        let alice_alloc = runtime.allocate_relay_connector(
            AllocationRequest {
                workspace,
                device: alice_id,
                allocation_id: Id::new(100)?,
                path: RoutePath::Relayed { destination: dest },
                cursor: Cursor { epoch: 1, seq: 0 },
            },
            &routes,
            true,
        )?;
        let bob_alloc = runtime.allocate_relay_connector(
            AllocationRequest {
                workspace,
                device: bob_id,
                allocation_id: Id::new(200)?,
                path: RoutePath::Relayed { destination: dest },
                cursor: Cursor { epoch: 1, seq: 0 },
            },
            &routes,
            true,
        )?;

        let cursor = Cursor { epoch: 1, seq: 1 };
        let msg = RelayMessage {
            kind: RelayPayloadKind::Command,
            cursor,
            payload: b"secret-relay-command".to_vec(),
        };
        let frame = alice_key.seal_for(workspace, alice_id, bob, 7, &msg)?;
        runtime.forward_relay_frame(alice_alloc.allocation.lease(), frame, &routes, true)?;
        let drained = runtime.drain_relay_frames(bob_alloc.allocation.lease())?;
        assert_eq!(drained.len(), 1);
        let opened = bob_key.open_from(bob_id, alice, &drained[0])?;
        assert_eq!(opened, msg);
        assert_eq!(
            runtime.accept_relay_cursor(workspace, alice_id, opened.cursor),
            CursorDecision::Deliver
        );
        assert_eq!(
            runtime.accept_relay_cursor(workspace, alice_id, opened.cursor),
            CursorDecision::Duplicate
        );

        let candidate = runtime.prepare_relay_upgrade(
            bob_alloc.allocation.lease(),
            RoutePath::Direct {
                endpoint: "192.168.1.5:47625".to_owned(),
            },
            bob,
            cursor,
            &routes,
            true,
        )?;
        let upgraded = runtime.commit_relay_upgrade(candidate, Id::new(201)?, &routes, true)?;
        assert_eq!(
            runtime.release_relay_connector(bob_alloc.allocation.lease()),
            Err(Reason::Stale)
        );
        runtime.release_relay_connector(upgraded.lease())?;

        runtime.revoke_relay_device(workspace, alice_id, 2);
        assert_eq!(
            runtime.drain_relay_frames(alice_alloc.allocation.lease()),
            Err(Reason::Denied)
        );
        Ok(())
    }
}
