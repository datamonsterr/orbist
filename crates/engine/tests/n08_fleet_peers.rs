#![allow(clippy::unwrap_used, clippy::panic)]

use std::{
    fmt::Write as _,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use orbist_engine::execution::{
    self, Drain, FleetPeers, InstallError, InstallStep, Installation, MemberStanding, Peers,
    Proposal, ProposalRefusal, ReleaseChannel, UpdateHost,
};
use orbist_fleet::{Follower, Link, Relay, Remote, Replica, Reply, Request, Topology};
use orbist_net::{MemoryNetwork, MemoryTransport};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use orbist_store::Store;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const PAYLOAD: &[u8] = b"orbist release";
const NAMES: [&str; 3] = ["desk", "spare", "judge"];

struct Machine;

impl UpdateHost for Machine {
    fn drain(&mut self) -> Drain {
        Drain::Quiet
    }

    fn target(&self) -> (String, String) {
        ("linux".to_owned(), "x86_64".to_owned())
    }

    fn download(&mut self, _url: &str) -> Option<Vec<u8>> {
        Some(PAYLOAD.to_vec())
    }

    fn metadata_signed(&self, _manifest: &str) -> bool {
        true
    }

    fn platform_signed(&self, _payload: &[u8]) -> bool {
        true
    }

    fn free_bytes(&self) -> u64 {
        u64::MAX
    }

    fn reads_current_data(&self, _version: &str) -> bool {
        true
    }

    fn restore(&mut self, _version: &str) -> bool {
        true
    }

    fn apply(&mut self, _version: &str, _step: InstallStep<'_>) -> Result<(), InstallError> {
        Ok(())
    }
}

fn manifest() -> String {
    let digest = Sha256::digest(PAYLOAD)
        .iter()
        .fold(String::new(), |mut digest, byte| {
            write!(digest, "{byte:02x}").unwrap();
            digest
        });
    serde_json::json!({
        "schemaVersion": 1,
        "version": "2.0.0",
        "channel": "stable",
        "minSupportedVersion": "1.0.0",
        "releaseNotesUrl": "https://releases.example/2.0.0",
        "artifacts": [{
            "os": "linux",
            "arch": "x86_64",
            "url": "https://releases.example/2.0.0/orbist.tar.gz",
            "sha256": digest,
        }],
    })
    .to_string()
}

fn store(directory: &TempDir, file: &str) -> Store {
    Store::open(&directory.path().join(file)).unwrap()
}

fn journal(directory: &TempDir, name: &str) -> Store {
    let mut journal = store(directory, &format!("{name}-journal"));
    let installation = Installation {
        version: "1.0.0".to_owned(),
        ..Installation::default()
    };
    execution::register_install(&mut journal, name, installation).unwrap();
    journal
}

fn installed(journal: &Mutex<Store>, name: &str) -> String {
    execution::update_state(&*journal.lock().unwrap(), name)
        .unwrap()
        .installation
        .version
}

struct Member {
    name: &'static str,
    journal: Arc<Mutex<Store>>,
}

struct Fleet {
    relay: Relay,
    transports: Vec<Arc<MemoryTransport>>,
    members: Vec<Member>,
    directory: TempDir,
}

fn address(index: usize) -> SocketAddr {
    SocketAddr::from(([100, 64, 3, u8::try_from(index).unwrap() + 1], 4101))
}

impl Fleet {
    fn start(serving: &[&str]) -> Self {
        let network = MemoryNetwork::new();
        let relay = Relay::start().unwrap();
        let topology = Topology {
            data_voters: vec!["desk".to_owned(), "spare".to_owned()],
            witness: Some("judge".to_owned()),
        };
        let mut transports = Vec::new();
        let mut members = Vec::new();
        let directory = TempDir::new().unwrap();
        for (index, name) in NAMES.into_iter().enumerate() {
            let identity = PeerIdentity {
                node_key: NodeKey(name.to_owned()),
                tailnet_id: TailnetId("team".to_owned()),
                device_name: name.to_owned(),
            };
            let transport = Arc::new(network.bind(identity, address(index)));
            transports.push(Arc::clone(&transport));
            let store = store(&directory, name);
            let link = Link::new(Replica::open(name, store, topology.clone()).unwrap());
            let journal = Arc::new(Mutex::new(journal(&directory, name)));
            let kept = Arc::clone(&journal);
            link.answer_members(move |caller, body| {
                execution::answer_member(
                    &mut *kept.lock().unwrap(),
                    name,
                    caller,
                    MemberStanding {
                        opted_in: true,
                        restarting: false,
                    },
                    &mut Machine,
                    body,
                )
            });
            if serving.contains(&name) {
                relay.serve(transport, link, |_| true);
            }
            members.push(Member { name, journal });
        }
        Self {
            relay,
            transports,
            members,
            directory,
        }
    }

    fn peers(&self, from: usize) -> FleetPeers<Remote<MemoryTransport>> {
        let remotes = NAMES
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != from)
            .map(|(index, name)| {
                Remote::new(
                    self.relay.clone(),
                    Arc::clone(&self.transports[from]),
                    *name,
                    address(index),
                    Duration::from_secs(5),
                )
            })
            .collect();
        let voters = NAMES.map(str::to_owned).to_vec();
        FleetPeers::new(NAMES[from], voters, remotes)
    }

    fn version(&self, name: &str) -> String {
        let member = self.members.iter().find(|member| member.name == name);
        installed(&member.unwrap().journal, name)
    }
}

fn proposal(coordinator: &str) -> Proposal {
    Proposal {
        manifest: manifest(),
        version: "2.0.0".to_owned(),
        channel: ReleaseChannel::Stable,
        coordinator: coordinator.to_owned(),
        epoch: 1,
    }
}

#[test]
fn the_coordinator_rolls_a_release_onto_members_over_the_transport() {
    let fleet = Fleet::start(&NAMES);
    let mut home = journal(&fleet.directory, "desk-home");
    execution::register_install(
        &mut home,
        "desk",
        Installation {
            version: "1.0.0".to_owned(),
            ..Installation::default()
        },
    )
    .unwrap();
    execution::offer_release(&mut home, "desk", &manifest()).unwrap();
    let members = NAMES.map(str::to_owned).to_vec();
    let mut peers = fleet.peers(0);
    execution::roll_fleet(&mut home, "desk", &members, 1, &mut Machine, &mut peers).unwrap();
    assert_eq!(fleet.version("spare"), "2.0.0");
    assert_eq!(fleet.version("judge"), "2.0.0");
    assert_eq!(peers.attest("spare").unwrap().version, "2.0.0");
    let rollout = execution::update_state(&home, "desk").unwrap().rollout;
    assert!(
        rollout.contains(&"quorum retained".to_owned()),
        "{rollout:?}"
    );
}

#[test]
fn the_coordinator_stays_when_restarting_it_would_lose_quorum() {
    let fleet = Fleet::start(&["desk", "spare"]);
    let mut home = journal(&fleet.directory, "desk-home");
    execution::register_install(
        &mut home,
        "desk",
        Installation {
            version: "1.0.0".to_owned(),
            ..Installation::default()
        },
    )
    .unwrap();
    execution::offer_release(&mut home, "desk", &manifest()).unwrap();
    let members = NAMES.map(str::to_owned).to_vec();
    let mut peers = fleet.peers(0);
    execution::roll_fleet(&mut home, "desk", &members, 1, &mut Machine, &mut peers).unwrap();
    let state = execution::update_state(&home, "desk").unwrap();
    assert_eq!(state.installation.version, "1.0.0");
    assert!(
        state
            .rollout
            .join(", ")
            .ends_with("desk, restarting it would lose quorum, manual upgrade"),
        "{:?}",
        state.rollout
    );
}

#[test]
fn a_member_refuses_a_proposal_from_a_node_that_does_not_lead() {
    let fleet = Fleet::start(&NAMES);
    let mut peers = fleet.peers(1);
    let refused = peers.propose("judge", &proposal("spare"));
    assert_eq!(refused, Err(ProposalRefusal::Coordinator));
    let posing = peers.propose("judge", &proposal("desk"));
    assert_eq!(posing, Err(ProposalRefusal::Coordinator));
    assert_eq!(fleet.version("judge"), "1.0.0");
}

#[test]
fn a_silent_member_is_offline_and_costs_quorum() {
    let fleet = Fleet::start(&["desk", "spare"]);
    let mut peers = fleet.peers(0);
    assert!(peers.reachable("spare"));
    assert!(!peers.reachable("judge"));
    assert!(peers.quorum_without("judge"));
    assert!(!peers.quorum_without("spare"));
    assert_eq!(peers.census("spare").offline, 2);
    assert!(peers.attest("judge").is_none());
}

struct Forgetful(Remote<MemoryTransport>);

impl Follower for Forgetful {
    fn id(&self) -> &str {
        self.0.id()
    }

    fn call(&self, request: Request) -> Option<Reply> {
        let lost = matches!(&request, Request::Member(body) if body.contains("Propose"));
        let reply = self.0.call(request);
        if lost { None } else { reply }
    }
}

#[test]
fn a_member_whose_reply_is_lost_counts_once_it_attests() {
    let fleet = Fleet::start(&NAMES);
    let spare = Remote::new(
        fleet.relay.clone(),
        Arc::clone(&fleet.transports[0]),
        "spare",
        address(1),
        Duration::from_secs(5),
    );
    let voters = NAMES.map(str::to_owned).to_vec();
    let mut peers = FleetPeers::new("desk", voters, vec![Forgetful(spare)]);
    assert!(peers.propose("spare", &proposal("desk")).is_ok());
    assert_eq!(fleet.version("spare"), "2.0.0");
}
