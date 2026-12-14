#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::{net::SocketAddr, sync::Arc, time::Duration};

use common::{replica, topology};
use orbist_fleet::{Link, Relay, Remote, Tick, Watchdog};
use orbist_net::{MemoryNetwork, MemoryTransport};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};

const NAMES: [&str; 3] = ["a", "b", "w"];
const BEAT: Duration = Duration::from_secs(5);

fn address(index: usize) -> SocketAddr {
    SocketAddr::from(([100, 64, 2, u8::try_from(index).unwrap() + 1], 4101))
}

struct Member {
    link: Link,
    peers: Vec<Remote<MemoryTransport>>,
    watch: Watchdog,
}

impl Member {
    fn tick(&mut self) -> Tick {
        self.watch.tick(&self.link, &mut self.peers, BEAT).unwrap()
    }
}

fn members(network: &MemoryNetwork) -> Vec<Member> {
    let relay = Relay::start().unwrap();
    let topology = topology(&["a", "b"], Some("w"));
    let transports: Vec<Arc<MemoryTransport>> = NAMES
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let identity = PeerIdentity {
                node_key: NodeKey((*name).to_owned()),
                tailnet_id: TailnetId("team".to_owned()),
                device_name: (*name).to_owned(),
            };
            Arc::new(network.bind(identity, address(index)))
        })
        .collect();
    NAMES
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let link = Link::new(replica(name, &topology));
            relay.serve(Arc::clone(&transports[index]), link.clone(), |_| true);
            let peers = NAMES
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .map(|(other, peer)| {
                    Remote::new(
                        relay.clone(),
                        Arc::clone(&transports[index]),
                        *peer,
                        address(other),
                        Duration::from_secs(2),
                    )
                })
                .collect();
            Member {
                link,
                peers,
                watch: Watchdog::default(),
            }
        })
        .collect()
}

#[test]
fn missed_heartbeats_elect_the_standby_with_a_majority() {
    let network = MemoryNetwork::new();
    let mut members = members(&network);
    for _ in 0..8 {
        assert_eq!(members[0].tick(), Tick::Leading);
        assert_eq!(members[1].tick(), Tick::Following);
    }
    network.set_running(&NodeKey("a".to_owned()), false);
    let ticks: Vec<Tick> = (0..5).map(|_| members[1].tick()).collect();
    assert!(ticks.contains(&Tick::Elected(2)), "{ticks:?}");
    assert_eq!(members[1].link.lock().authority(), Some(2));
    assert_eq!(members[2].tick(), Tick::Following);
}

#[test]
fn a_standby_cut_off_from_the_majority_never_campaigns() {
    let network = MemoryNetwork::new();
    let mut members = members(&network);
    members[0].tick();
    for name in ["a", "w"] {
        network.partition(&NodeKey("b".to_owned()), &NodeKey(name.to_owned()));
    }
    let ticks: Vec<Tick> = (0..12).map(|_| members[1].tick()).collect();
    assert!(ticks.contains(&Tick::Blocked), "{ticks:?}");
    assert_eq!(members[1].link.lock().generation(), 1);
}
