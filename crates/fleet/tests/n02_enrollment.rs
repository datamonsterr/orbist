#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use orbist_fleet::{Coordinator, Durable, ReplicaError, Session};
use orbist_protocol::{
    Advertisement, DeviceKey, Message, NodeKey, PairingAccept, PairingOffer, PeerIdentity,
    ProtocolVersion, Refusal, Role, TailnetId, Timestamp, Transcript,
};
use orbist_store::{Change, Record, Scope, Store};
use std::{
    net::SocketAddr,
    path::Path,
    process::Command,
    sync::{Barrier, Mutex},
    thread,
};

const EXPIRES: Timestamp = Timestamp(100);

fn peer(id: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(id.into()),
        tailnet_id: TailnetId("acme".into()),
        device_name: "box".into(),
    }
}

fn restore(path: &Path) -> Coordinator {
    Coordinator::restore(
        peer("home"),
        SocketAddr::from(([127, 0, 0, 1], 4100)),
        Store::open(path).unwrap(),
    )
    .unwrap()
}

fn request(home: &Coordinator, worker: &PeerIdentity, offer: &PairingOffer) -> (Session, Message) {
    let session = home.open(worker.clone()).unwrap();
    let Message::Challenge { nonce } = session.challenge() else {
        panic!()
    };
    let proof = DeviceKey::generate()
        .unwrap()
        .prove(&Transcript {
            nonce: &nonce,
            identity: worker,
            role: offer.role,
        })
        .unwrap();
    (
        session,
        Message::PairingAccept(PairingAccept {
            offer_id: offer.offer_id,
            secret: offer.secret,
            role: offer.role,
            advertisement: Advertisement::new(ProtocolVersion::CURRENT, &["heartbeat"]),
            proof,
        }),
    )
}

fn redeem(
    home: &mut Coordinator,
    worker: &PeerIdentity,
    offer: &PairingOffer,
    now: Timestamp,
) -> Result<Message, Refusal> {
    let (mut session, message) = request(home, worker, offer);
    home.receive(&mut session, message, now)
}

#[test]
fn constrain_pairing_offer() {
    let path = common::scratch("scope").join("home.redb");
    let mut home = restore(&path);
    let offer = home.issue_offer("box", Role::Worker, EXPIRES).unwrap();
    let worker = peer("one");
    let mut renamed = worker.clone();
    renamed.device_name = "other".into();
    let mut elevated = offer.clone();
    elevated.role = Role::Standby;
    let mut other = Coordinator::new(peer("other"), offer.home.address);
    assert_eq!(
        redeem(&mut other, &worker, &offer, Timestamp(1)),
        Err(Refusal::UnknownCredential)
    );
    assert_eq!(other.confirms(&worker), Err(Refusal::NotEnrolled));
    assert_eq!(
        redeem(&mut home, &renamed, &offer, Timestamp(1)),
        Err(Refusal::OutOfScope)
    );
    assert_eq!(
        redeem(&mut home, &worker, &elevated, Timestamp(1)),
        Err(Refusal::OutOfScope)
    );
    assert_eq!(
        redeem(&mut home, &worker, &offer, EXPIRES),
        Err(Refusal::CredentialExpired)
    );
    let revoked = home
        .issue_offer("box", Role::Worker, Timestamp(200))
        .unwrap();
    home.revoke_offer(&revoked.offer_id).unwrap();
    assert_eq!(
        redeem(&mut home, &worker, &revoked, EXPIRES),
        Err(Refusal::UnknownCredential)
    );
    drop(home);
    let mut home = restore(&path);
    assert_eq!(
        redeem(&mut home, &worker, &revoked, EXPIRES),
        Err(Refusal::UnknownCredential)
    );
    assert_eq!(home.records(Scope::Devices).unwrap(), []);
    assert_eq!(home.confirms(&worker), Err(Refusal::NotEnrolled));
}

struct Crash {
    store: Store,
    after: bool,
}
impl Durable for Crash {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        Ok(self.store.records(scope)?)
    }
    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        if self.after {
            self.store.apply(changes)?;
        }
        std::process::exit(42)
    }
}

#[test]
fn consume_join_atomically() {
    if let Some(path) = std::env::var_os("ORBIST_N02_CRASH_STORE") {
        let offer: PairingOffer = std::env::var("ORBIST_N02_OFFER").unwrap().parse().unwrap();
        let crash = Crash {
            store: Store::open(Path::new(&path)).unwrap(),
            after: std::env::var_os("ORBIST_N02_AFTER").is_some(),
        };
        let mut home =
            Coordinator::restore(offer.home.identity.clone(), offer.home.address, crash).unwrap();
        redeem(&mut home, &peer("first"), &offer, Timestamp(1)).unwrap();
        panic!();
    }
    for after in [false, true] {
        let path = common::scratch("consume").join("home.redb");
        let offer = restore(&path)
            .issue_offer("box", Role::Worker, EXPIRES)
            .unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", "consume_join_atomically"])
            .env("ORBIST_N02_CRASH_STORE", &path)
            .env("ORBIST_N02_OFFER", offer.to_token().unwrap());
        if after {
            child.env("ORBIST_N02_AFTER", "1");
        }
        assert_eq!(child.status().unwrap().code(), Some(42));
        let home = restore(&path);
        assert_eq!(
            home.records(Scope::Devices).unwrap().len(),
            usize::from(after)
        );
        if after {
            home.confirms(&peer("first")).unwrap();
        }
        let requests = ["second", "third"].map(|id| request(&home, &peer(id), &offer));
        let home = Mutex::new(home);
        let start = Barrier::new(2);
        let results = thread::scope(|scope| {
            let contenders = requests.map(|(mut session, message)| {
                let (home, start) = (&home, &start);
                scope.spawn(move || {
                    start.wait();
                    home.lock()
                        .unwrap()
                        .receive(&mut session, message, Timestamp(2))
                })
            });
            contenders.map(|handle| handle.join().unwrap())
        });
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Ok(Message::Welcome { .. })))
                .count(),
            usize::from(!after)
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Err(Refusal::CredentialReused)))
                .count(),
            1 + usize::from(after)
        );
        drop(home);
        let mut home = restore(&path);
        assert_eq!(
            redeem(&mut home, &peer("fourth"), &offer, Timestamp(3)),
            Err(Refusal::CredentialReused)
        );
        assert_eq!(home.records(Scope::Devices).unwrap().len(), 1);
    }
}

#[test]
fn reject_mutated_join() {
    let path = common::scratch("mutated").join("home.redb");
    let mut home = restore(&path);
    let mut offer = home.issue_offer("box", Role::Worker, EXPIRES).unwrap();
    let token = offer.to_token().unwrap();
    let worker = peer("one");
    for broken in [token[..token.len() / 2].to_owned(), format!("{token}!")] {
        let error = broken.parse::<PairingOffer>().unwrap_err();
        assert!(!format!("{error} {error:?}").contains(&broken));
    }
    offer.secret[0] ^= 1;
    let corrupt = offer.to_token().unwrap();
    let error = redeem(&mut home, &worker, &corrupt.parse().unwrap(), Timestamp(1)).unwrap_err();
    assert_eq!(error, Refusal::UnknownCredential);
    assert!(!format!("{error} {error:?}").contains(&corrupt));
    assert_eq!(home.confirms(&worker), Err(Refusal::NotEnrolled));
    assert_eq!(home.records(Scope::Devices).unwrap(), []);
    redeem(&mut home, &worker, &token.parse().unwrap(), Timestamp(2)).unwrap();
}
