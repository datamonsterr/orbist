#![allow(clippy::unwrap_used, clippy::panic)]

use std::{collections::BTreeMap, net::SocketAddr, sync::Arc};

use orbist_engine::execution::{
    Custodian, CustodyError, Disclosure, Handle, Refused, Request, Vault, VaultError, permit,
    policy_revision, redeem,
};
use orbist_fleet::{CONSENT_GATE, Coordinator, Device, SessionError, exchange};
use orbist_net::{MemoryNetwork, MemoryTransport, Transport};
use orbist_policy::{Operation, Permission};
use orbist_protocol::{DeviceKey, NodeKey, PeerIdentity, Role, TailnetId, Timestamp};
use orbist_store::Store;
use secrecy::{ExposeSecret, SecretString};

const HOME: u8 = 1;
const LATER: Timestamp = Timestamp(1_000_000);
const ACTION: &str = "forge.push";

fn identity(name: &str, tailnet: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId(tailnet.into()),
        device_name: name.into(),
    }
}

fn address(last: u8) -> SocketAddr {
    SocketAddr::from(([100, 64, 0, last], 4100))
}

struct Peer {
    device: Device,
    transport: MemoryTransport,
}

impl Peer {
    fn key(&self) -> NodeKey {
        self.transport.local_identity().node_key.clone()
    }
}

struct Rig {
    network: MemoryNetwork,
    home: MemoryTransport,
    coordinator: Coordinator,
}

impl Rig {
    fn new() -> Self {
        let network = MemoryNetwork::new();
        let home = network.bind(identity("home", "acme"), address(HOME));
        let coordinator = Coordinator::new(home.local_identity().clone(), address(HOME));
        Self {
            network,
            home,
            coordinator,
        }
    }

    fn peer(&self, name: &str, tailnet: &str, last: u8, role: Role) -> Peer {
        Peer {
            device: Device::new(DeviceKey::generate().unwrap(), role),
            transport: self.network.bind(identity(name, tailnet), address(last)),
        }
    }

    fn offer(&mut self, name: &str, role: Role, peer: &mut Peer) {
        let offer = self.coordinator.issue_offer(name, role, LATER).unwrap();
        peer.device.accept_offer(offer);
    }

    async fn sync(&mut self, peer: &mut Peer, now: u64) -> Result<(), SessionError> {
        exchange(
            &mut self.coordinator,
            &self.home,
            &mut peer.device,
            &peer.transport,
            Timestamp(now),
        )
        .await
    }

    async fn worker(&mut self, name: &str, last: u8) -> Peer {
        let mut peer = self.peer(name, "acme", last, Role::Worker);
        self.offer(name, Role::Worker, &mut peer);
        self.sync(&mut peer, 0).await.unwrap();
        peer
    }
}

fn push(pin: &NodeKey, policy_revision: u64) -> Operation {
    Operation {
        actor: "worker".to_owned(),
        project: "alpha".to_owned(),
        task: "push alpha".to_owned(),
        attempt: "1".to_owned(),
        step: "push".to_owned(),
        pin: pin.0.clone(),
        selection: "local".to_owned(),
        action: ACTION.to_owned(),
        command_revision: 1,
        inputs: BTreeMap::new(),
        data_version: "1".to_owned(),
        scope: "push".to_owned(),
        destination: "forge".to_owned(),
        policy_revision,
        config_revision: 1,
        secrets: BTreeMap::new(),
    }
}

#[tokio::test(start_paused = true)]
async fn bind_secret_custodian() {
    let mut rig = Rig::new();
    let worker = rig.worker("worker", 2).await;
    let mut pending = rig.peer("pending", "acme", 3, Role::Worker);
    rig.offer("pending", Role::Worker, &mut pending);
    let impostor = PeerIdentity {
        node_key: NodeKey("node-impostor".into()),
        ..identity("worker", "acme")
    };
    let scratch = tempfile::tempdir().unwrap();
    let mut journal = Store::open(&scratch.path().join("orbist.redb")).unwrap();
    permit(&mut journal, ACTION, Permission::Allow).unwrap();
    let operation = push(&worker.key(), policy_revision(&journal, ACTION).unwrap());
    let mut custodian = Custodian::default();
    custodian.hold("forge-token", SecretString::from("canary".to_owned()));
    let handle = Handle {
        secret: "forge-token".into(),
        recipient: worker.key(),
        scope: "push alpha".into(),
        expires_at: Timestamp(10),
    };
    assert!(
        rig.coordinator
            .capabilities(&worker.key())
            .contains(CONSENT_GATE)
    );
    let confirmed = worker.transport.local_identity().clone();
    let mut secret = |home: &Coordinator, peer: &PeerIdentity, task: &str, now: u64| {
        let request = Request {
            effect: "push",
            operation: &operation,
            peer,
            now,
        };
        match redeem(&journal, &request, &mut custodian, home, task, &handle) {
            Ok(secret) => Ok(secret.expose_secret().to_owned()),
            Err(Refused::Custody(refusal)) => Err(refusal),
            Err(other) => panic!("{other}"),
        }
    };

    let home = &mut rig.coordinator;
    assert_eq!(
        secret(home, pending.transport.local_identity(), "push alpha", 0),
        Err(CustodyError::Enrollment)
    );
    assert_eq!(
        secret(home, &impostor, "push alpha", 0),
        Err(CustodyError::Enrollment)
    );
    assert_eq!(
        secret(home, &identity("worker", "other"), "push alpha", 0),
        Err(CustodyError::Tailnet)
    );
    assert_eq!(
        secret(home, &confirmed, "push beta", 0),
        Err(CustodyError::Scope)
    );
    assert_eq!(
        secret(home, &confirmed, "push alpha", 10),
        Err(CustodyError::Expired)
    );
    assert_eq!(
        secret(home, &confirmed, "push alpha", 0),
        Ok("canary".to_owned())
    );
    home.withdraw_capability(&worker.key(), CONSENT_GATE)
        .unwrap();
    assert_eq!(
        secret(home, &confirmed, "push alpha", 0),
        Err(CustodyError::Gate)
    );
    rig.coordinator.revoke(&worker.key()).unwrap();
    assert_eq!(
        secret(&rig.coordinator, &confirmed, "push alpha", 0),
        Err(CustodyError::Enrollment)
    );
    assert_eq!(
        custodian.history(),
        [Disclosure {
            node: worker.key(),
            secret: "forge-token".into(),
            scope: "push alpha".into(),
        }]
    );
}

#[derive(Debug, Default)]
struct MemoryVault(std::sync::Mutex<BTreeMap<String, String>>);

impl Vault for MemoryVault {
    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError> {
        self.0
            .lock()
            .unwrap()
            .insert(name.to_owned(), secret.expose_secret().to_owned());
        Ok(())
    }

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .map(SecretString::from))
    }

    fn remove(&self, name: &str) -> Result<(), VaultError> {
        self.0.lock().unwrap().remove(name);
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn redeem_vault_secrets_after_restart() {
    let mut rig = Rig::new();
    let worker = rig.worker("worker", 2).await;
    let scratch = tempfile::tempdir().unwrap();
    let mut journal = Store::open(&scratch.path().join("orbist.redb")).unwrap();
    permit(&mut journal, ACTION, Permission::Allow).unwrap();
    let operation = push(&worker.key(), policy_revision(&journal, ACTION).unwrap());
    let vault = Arc::new(MemoryVault::default());
    Custodian::backed_by(vault.clone())
        .keep("forge-token", SecretString::from("canary".to_owned()))
        .unwrap();
    let handle = Handle {
        secret: "forge-token".into(),
        recipient: worker.key(),
        scope: "push alpha".into(),
        expires_at: Timestamp(10),
    };
    let peer = worker.transport.local_identity().clone();
    let request = Request {
        effect: "push",
        operation: &operation,
        peer: &peer,
        now: 0,
    };
    let mut restarted = Custodian::backed_by(vault.clone());
    let secret = redeem(
        &journal,
        &request,
        &mut restarted,
        &rig.coordinator,
        "push alpha",
        &handle,
    )
    .unwrap();
    assert_eq!(secret.expose_secret(), "canary");
    restarted.forget("forge-token").unwrap();
    assert!(matches!(
        redeem(
            &journal,
            &request,
            &mut Custodian::backed_by(vault),
            &rig.coordinator,
            "push alpha",
            &handle,
        ),
        Err(Refused::Custody(CustodyError::Unknown))
    ));
}
