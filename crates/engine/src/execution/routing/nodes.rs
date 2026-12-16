use std::collections::{BTreeMap, BTreeSet};

use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::{NodeKey, PeerIdentity};
use orbist_store::{Change, Record, Scope};

use super::{Blocked, Judge, Launch, Machine, PlacementReview, Station, review_placement};

struct Preview(Vec<Record>);

impl Durable for Preview {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only record listing for the preview journal");
        Ok(self
            .0
            .iter()
            .filter(|r| r.scope == scope)
            .cloned()
            .collect())
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        orbist_trace::skip!("In-memory preview journal write that never reaches storage");
        for change in changes {
            match change {
                Change::Put(record) => {
                    self.0.retain(|r| r.key != record.key);
                    self.0.push(record.clone());
                }
                Change::Delete { key, .. } => self.0.retain(|r| &r.key != key),
            }
        }
        Ok(())
    }
}

struct Deterministic;

impl Judge for Deterministic {
    fn legacy_worker_judgment(&self) -> bool {
        orbist_trace::skip!("Constant judge answer");
        false
    }

    fn choose(&mut self, _: &str, _: &[&str]) -> Option<String> {
        orbist_trace::skip!("Constant judge answer");
        None
    }
}

pub fn review_nodes(
    home: &Coordinator,
    task: &str,
    nodes: &[NodeKey],
    pinned: Option<&NodeKey>,
    now: u64,
) -> Result<PlacementReview, ReplicaError> {
    orbist_trace::event!("routing.nodes_reviewed", "task": task, "nodes": nodes.len());
    let local = home.identity();
    let mut peers = BTreeMap::new();
    for node in nodes {
        let peer = if node == &local.node_key {
            local.clone()
        } else if let Some(name) = home.member_name(node) {
            PeerIdentity {
                node_key: node.clone(),
                device_name: name.to_owned(),
                tailnet_id: local.tailnet_id.clone(),
            }
        } else {
            continue;
        };
        if peers
            .get(&peer.device_name)
            .is_some_and(|previous: &PeerIdentity| previous.node_key != *node)
        {
            return Ok(PlacementReview {
                decision: Err(Blocked::MachineGone),
                node: None,
                reasons: BTreeMap::from([(
                    peer.device_name,
                    "duplicate machine name, rename one device".into(),
                )]),
            });
        }
        peers.insert(peer.device_name.clone(), peer);
    }
    let pin = pinned.and_then(|id| peers.values().find(|peer| &peer.node_key == id));
    if pinned.is_some() && pin.is_none() {
        return Ok(PlacementReview {
            decision: Err(Blocked::MachineGone),
            node: None,
            reasons: BTreeMap::new(),
        });
    }
    let stations: Vec<_> = peers
        .values()
        .map(|peer| Station {
            peer,
            online: true,
            machine: Machine {
                id: &peer.device_name,
                grants: BTreeSet::new(),
                signed_in: BTreeSet::new(),
                applied: BTreeMap::new(),
                unsupported: BTreeSet::new(),
            },
        })
        .collect();
    let launch = Launch {
        task,
        needs: &[],
        portable: &BTreeSet::new(),
        pinned: pin.map(|peer| peer.device_name.as_str()),
        now,
    };
    let mut preview = Preview(home.records(Scope::Engine)?);
    Ok(review_placement(
        &mut preview,
        home,
        &launch,
        &stations,
        &mut Deterministic,
    ))
}
