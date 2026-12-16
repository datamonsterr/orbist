#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;

use orbist_fleet::consensus::{
    Append, AppendReply, Fence, FenceReceipt, Node, Payload, Takeover, Topology, VoteReply,
    VoteRequest, Watermark, admits_generation,
};
use stateright::{Checker, HasDiscoveries, Model, Property, UniformChooser};

const EXHAUSTIVE_DEPTH: usize = 8;
const RANDOM_DEPTH: usize = 60;
const RANDOM_STATES: usize = 120_000;
const PROPOSALS: u8 = 2;
const CAMPAIGNS: u8 = 3;
const KILLS: u8 = 2;
const TAKEOVERS: u8 = 2;

const TWO_WRITERS: &str = "one writer per generation";
const STALE_WRITER: &str = "a stale generation never writes";
const LOST: &str = "no acknowledged change is lost";
const COPIES: &str = "an acknowledgment needs data copies";
const WITNESS: &str = "a witness never leads";
const CONTESTED: &str = "contested claimants hold";
const DISPATCH: &str = "a worker never goes back a generation";
const SUCCESSOR: &str = "a successor acknowledges";

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Packet {
    Vote(usize, VoteRequest),
    Watermark(usize, Watermark),
    Voted(usize, VoteReply),
    Append(usize, Append<u8>),
    Appended(usize, AppendReply),
    Handoff(usize, FenceReceipt),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World {
    nodes: Vec<Node<u8>>,
    network: BTreeSet<Packet>,
    receipts: BTreeSet<FenceReceipt>,
    acknowledged: BTreeSet<(u64, u64, usize, Option<u8>)>,
    broken: BTreeSet<&'static str>,
    off: BTreeSet<usize>,
    worker: u64,
    proposals: u8,
    campaigns: u8,
    kills: u8,
    takeovers: u8,
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Deliver(Packet),
    Propose(usize),
    Send(usize, usize),
    Campaign(usize),
    Kill(usize),
    Start(usize),
    Fence(usize),
    TakeOver(usize, Option<Fence>),
    Release(usize, usize),
    Readmit(usize, usize),
    Choose(usize, Fence),
    Dispatch(usize),
}

struct Cluster {
    names: &'static [&'static str],
    topology: Topology,
    conflicting: bool,
}

fn topology(data: &[&str], witness: Option<&str>) -> Topology {
    Topology {
        data_voters: data.iter().map(|&node| node.to_owned()).collect(),
        witness: witness.map(str::to_owned),
    }
}

impl Cluster {
    fn index(&self, name: &str) -> usize {
        self.names.iter().position(|known| *known == name).unwrap()
    }

    fn apply(&self, world: &mut World, step: Step) -> Option<()> {
        match step {
            Step::Deliver(packet) => self.deliver(world, packet),
            Step::Propose(node) => {
                world.proposals += 1;
                let value = world.proposals;
                self.act(world, node, |node| node.propose(value).ok().map(drop))
            }
            Step::Send(from, to) => {
                if let Some(mark) = world.nodes[from].watermark_for(self.names[to]) {
                    world.network.insert(Packet::Watermark(to, mark));
                    return Some(());
                }
                let append = world.nodes[from].append_for(self.names[to])?;
                world.network.insert(Packet::Append(to, append));
                Some(())
            }
            Step::Campaign(node) => {
                world.campaigns += 1;
                let request = self.act(world, node, |node| node.campaign(0).ok())?;
                for voter in 0..self.names.len() {
                    if voter != node {
                        world.network.insert(Packet::Vote(voter, request.clone()));
                    }
                }
                Some(())
            }
            Step::Kill(node) => {
                world.kills += 1;
                world.nodes[node].restart();
                world.off.insert(node);
                Some(())
            }
            Step::Start(node) => {
                world.off.remove(&node);
                Some(())
            }
            Step::Fence(node) => {
                let generation = world.nodes[node].generation() + 1;
                let receipt = self.act(world, node, |node| node.fence(generation).ok())?;
                world.receipts.insert(receipt);
                Some(())
            }
            Step::TakeOver(node, fence) => {
                world.takeovers += 1;
                self.act(world, node, |node| {
                    node.take_over(Takeover::Manual { confirmed: true }, fence.as_ref())
                        .ok()
                        .map(drop)
                })
            }
            Step::Release(from, to) => {
                let target = self.names[to];
                let receipt = self.act(world, from, |node| node.release(target).ok())?;
                world.network.insert(Packet::Handoff(to, receipt));
                Some(())
            }
            Step::Readmit(leader, node) => {
                let name = self.names[node];
                self.act(world, leader, |leader| leader.readmit(name).ok().map(drop))
            }
            Step::Choose(node, fence) => {
                self.act(world, node, |node| node.choose_self(&fence).ok().map(drop))
            }
            Step::Dispatch(node) => {
                let generation = world.nodes[node].authority()?;
                if admits_generation(world.worker, generation) {
                    if generation < world.worker {
                        world.broken.insert(DISPATCH);
                    }
                    world.worker = generation;
                }
                Some(())
            }
        }
    }

    fn recipient(packet: &Packet) -> usize {
        match packet {
            Packet::Vote(to, _)
            | Packet::Voted(to, _)
            | Packet::Append(to, _)
            | Packet::Appended(to, _)
            | Packet::Watermark(to, _)
            | Packet::Handoff(to, _) => *to,
        }
    }

    fn node_actions(&self, world: &World, at: usize, node: &Node<u8>, steps: &mut Vec<Step>) {
        let manual = self.topology.witness.is_none() && self.names.len() == 2;
        let others = (0..self.names.len()).filter(|&other| other != at);
        if node.authority().is_some() {
            if world.proposals < PROPOSALS {
                steps.push(Step::Propose(at));
            }
            steps.push(Step::Dispatch(at));
            for other in others {
                steps.push(Step::Send(at, other));
                steps.push(Step::Release(at, other));
                if manual {
                    steps.push(Step::Readmit(at, other));
                }
            }
        } else if !manual && world.campaigns < CAMPAIGNS {
            steps.push(Step::Campaign(at));
        }
        if !manual {
            return;
        }
        let receipts = world.receipts.iter().cloned().map(Fence::Receipt);
        let prior_off = world.off.contains(&self.index(node.leader()));
        if world.takeovers < TAKEOVERS {
            steps.push(Step::Fence(at));
            for fence in receipts
                .clone()
                .chain(prior_off.then_some(Fence::VerifiedOff))
            {
                steps.push(Step::TakeOver(at, Some(fence)));
            }
        }
        if node.contested() {
            let rival_off = (0..self.names.len()).any(|other| world.off.contains(&other));
            for fence in receipts.chain(rival_off.then_some(Fence::VerifiedOff)) {
                steps.push(Step::Choose(at, fence));
            }
        }
    }

    fn deliver(&self, world: &mut World, packet: Packet) -> Option<()> {
        match packet {
            Packet::Watermark(to, mark) => self.act(world, to, |node| {
                node.observe_watermark(&mark).then_some(())
            }),
            Packet::Vote(voter, request) => {
                let from = self.index(&request.candidate);
                let reply = self.act(world, voter, |node| Some(node.on_vote(&request)))?;
                world.network.insert(Packet::Voted(from, reply));
                Some(())
            }
            Packet::Voted(candidate, reply) => self.act(world, candidate, |node| {
                node.on_vote_reply(&reply).ok().map(drop)
            }),
            Packet::Append(to, append) => {
                let from = self.index(&append.leader);
                let reply = self.act(world, to, |node| Some(node.on_append(append)))?;
                world.network.insert(Packet::Appended(from, reply));
                Some(())
            }
            Packet::Appended(leader, reply) => self.act(world, leader, |node| {
                let _outcome = node.on_append_reply(&reply).is_ok();
                Some(())
            }),
            Packet::Handoff(to, receipt) => self.act(world, to, |node| {
                node.accept_handoff(&receipt).ok().map(drop)
            }),
        }
    }

    fn act<R>(
        &self,
        world: &mut World,
        node: usize,
        step: impl FnOnce(&mut Node<u8>) -> Option<R>,
    ) -> Option<R> {
        let committed = world.nodes[node].commit();
        let contested = world.nodes[node].contested();
        let result = step(&mut world.nodes[node]);
        let after = &world.nodes[node];
        if after.authority().is_some() && after.commit() > committed {
            if contested {
                world.broken.insert(CONTESTED);
            }
            Self::acknowledge(world, node, committed);
        }
        self.audit(world);
        result
    }

    fn acknowledge(world: &mut World, node: usize, since: u64) {
        let leader = &world.nodes[node];
        let generation = leader.generation();
        let topology = leader.topology().clone();
        let mut acknowledged = Vec::new();
        for entry in &leader.log()[usize::try_from(since).unwrap()..] {
            if entry.index > leader.commit() {
                break;
            }
            let copies = world
                .nodes
                .iter()
                .filter(|other| {
                    topology.data_voters.iter().any(|voter| voter == other.id())
                        && other.log().iter().any(|held| held == entry)
                })
                .count();
            if copies < topology.data_voters.len().min(2) {
                world.broken.insert(COPIES);
            }
            let value = match entry.payload {
                Payload::Data(value) => Some(value),
                Payload::Barrier | Payload::Topology(_) => None,
            };
            acknowledged.push((generation, entry.index, node, value));
            let unknown_to_newer = world.acknowledged.iter().any(|&(newer, _, writer, _)| {
                newer > generation && !world.nodes[writer].log().contains(entry)
            });
            if unknown_to_newer {
                world.broken.insert(STALE_WRITER);
            }
        }
        for &(earlier, _, writer, _) in &world.acknowledged {
            if earlier == generation && writer != node {
                world.broken.insert(TWO_WRITERS);
            }
        }
        world.acknowledged.extend(acknowledged);
    }

    fn audit(&self, world: &mut World) {
        for node in &world.nodes {
            if node.authority().is_none() {
                continue;
            }
            if self.topology.witness.as_deref() == Some(node.id()) {
                world.broken.insert(WITNESS);
            }
            for &(generation, index, _, value) in &world.acknowledged {
                if node.generation() < generation {
                    continue;
                }
                let held = usize::try_from(index - 1)
                    .ok()
                    .and_then(|at| node.log().get(at));
                let kept = held.is_some_and(|entry| match &entry.payload {
                    Payload::Data(held) => value == Some(*held),
                    Payload::Barrier | Payload::Topology(_) => value.is_none(),
                });
                if !kept {
                    world.broken.insert(LOST);
                }
            }
        }
    }
}

impl Model for Cluster {
    type State = World;
    type Action = Step;

    fn init_states(&self) -> Vec<World> {
        let nodes = self
            .names
            .iter()
            .map(|&name| {
                let mut topology = self.topology.clone();
                if self.conflicting && name == self.names[1] {
                    topology.data_voters.reverse();
                }
                Node::new(name, topology)
            })
            .collect();
        vec![World {
            nodes,
            network: BTreeSet::new(),
            receipts: BTreeSet::new(),
            acknowledged: BTreeSet::new(),
            broken: BTreeSet::new(),
            off: BTreeSet::new(),
            worker: 0,
            proposals: 0,
            campaigns: 0,
            kills: 0,
            takeovers: 0,
        }]
    }

    fn actions(&self, world: &World, steps: &mut Vec<Step>) {
        let running = world
            .network
            .iter()
            .filter(|packet| !world.off.contains(&Cluster::recipient(packet)));
        steps.extend(running.cloned().map(Step::Deliver));
        steps.extend(world.off.iter().copied().map(Step::Start));
        for (at, node) in world.nodes.iter().enumerate() {
            if world.off.contains(&at) {
                continue;
            }
            if world.kills < KILLS {
                steps.push(Step::Kill(at));
            }
            self.node_actions(world, at, node, steps);
        }
        steps.retain(|step| self.next_state(world, step.clone()).is_some());
    }

    fn next_state(&self, last: &World, step: Step) -> Option<World> {
        let mut world = last.clone();
        self.apply(&mut world, step)?;
        (world != *last).then_some(world)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::always(TWO_WRITERS, |_, world: &World| {
                !world.broken.contains(TWO_WRITERS)
            }),
            Property::always(STALE_WRITER, |_, world: &World| {
                !world.broken.contains(STALE_WRITER)
            }),
            Property::always(LOST, |_, world: &World| !world.broken.contains(LOST)),
            Property::always(COPIES, |_, world: &World| !world.broken.contains(COPIES)),
            Property::always(
                "a witness never receives task replicas",
                |model, world: &World| {
                    world.nodes.iter().all(|n|model.topology.witness.as_deref()!=Some(n.id())||n.log().is_empty())&&world.network.iter().all(|p| !matches!(p,Packet::Append(i,_) if model.topology.witness.as_deref()==Some(model.names[*i])))
                },
            ),
            Property::always(WITNESS, |_, world: &World| !world.broken.contains(WITNESS)),
            Property::always(CONTESTED, |_, world: &World| {
                !world.broken.contains(CONTESTED)
            }),
            Property::always(DISPATCH, |_, world: &World| {
                !world.broken.contains(DISPATCH)
            }),
            Property::sometimes(SUCCESSOR, |_, world: &World| {
                world.acknowledged.iter().any(|ack| ack.0 > 1)
            }),
        ]
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    exhaustive_depth: usize,
    random_states: usize,
    seeds: u64,
}

const GATE: Bounds = Bounds {
    exhaustive_depth: EXHAUSTIVE_DEPTH,
    random_states: RANDOM_STATES,
    seeds: 1,
};

const EXTENDED: Bounds = Bounds {
    exhaustive_depth: 9,
    random_states: 500_000,
    seeds: 4,
};

fn check(cluster: fn() -> Cluster, successor: bool) {
    search(cluster, successor, GATE);
}

fn search(cluster: fn() -> Cluster, successor: bool, bounds: Bounds) {
    let exhaustive = cluster()
        .checker()
        .threads(1)
        .target_max_depth(bounds.exhaustive_depth)
        .finish_when(HasDiscoveries::AnyFailures)
        .spawn_bfs()
        .join();
    println!("exhaustive states {}", exhaustive.unique_state_count());
    let mut found = vec![("exhaustive", exhaustive.discoveries())];
    drop(exhaustive);
    std::thread::scope(|scope| {
        let mut simulations = Vec::new();
        for seed in 0..bounds.seeds {
            simulations.push(scope.spawn(move || {
                let random = cluster()
                    .checker()
                    .threads(1)
                    .target_max_depth(RANDOM_DEPTH)
                    .target_state_count(bounds.random_states)
                    .finish_when(HasDiscoveries::AnyFailures)
                    .spawn_simulation(7 + seed, UniformChooser)
                    .join();
                random.discoveries()
            }));
        }
        for simulation in simulations {
            found.push(("random", simulation.join().unwrap()));
        }
    });
    let mut reached = false;
    for (kind, discoveries) in found {
        for (name, path) in discoveries {
            if name == SUCCESSOR {
                reached = true;
            } else {
                panic!(
                    "{kind} counterexample to {name}: {:#?}",
                    path.into_actions()
                );
            }
        }
    }
    assert_eq!(reached, successor, "successor reachability");
}

fn three_data_voters() -> Cluster {
    Cluster {
        names: &["a", "b", "c"],
        topology: topology(&["a", "b", "c"], None),
        conflicting: false,
    }
}

fn two_data_voters_and_a_witness() -> Cluster {
    Cluster {
        names: &["a", "b", "w"],
        topology: topology(&["a", "b"], Some("w")),
        conflicting: false,
    }
}

fn two_machines() -> Cluster {
    Cluster {
        names: &["a", "b"],
        topology: topology(&["a", "b"], None),
        conflicting: false,
    }
}

fn equal_generation_claimants() -> Cluster {
    Cluster {
        names: &["a", "b"],
        topology: topology(&["a", "b"], None),
        conflicting: true,
    }
}

#[test]
fn three_data_voters_keep_the_safety_properties() {
    check(three_data_voters, true);
}

#[test]
fn two_data_voters_and_a_witness_keep_the_safety_properties() {
    check(two_data_voters_and_a_witness, true);
}

#[test]
fn two_machines_keep_the_safety_properties() {
    check(two_machines, true);
}

#[test]
fn equal_generation_claimants_keep_the_safety_properties() {
    check(equal_generation_claimants, true);
}

#[test]
#[ignore = "runs in its own CI job"]
fn extended_bounds_keep_the_safety_properties_for_three_data_voters() {
    search(three_data_voters, true, EXTENDED);
}

#[test]
#[ignore = "runs in its own CI job"]
fn extended_bounds_keep_the_safety_properties_for_two_data_voters_and_a_witness() {
    search(two_data_voters_and_a_witness, true, EXTENDED);
}

#[test]
#[ignore = "runs in its own CI job"]
fn extended_bounds_keep_the_safety_properties_for_two_machines() {
    search(two_machines, true, EXTENDED);
}

#[test]
#[ignore = "runs in its own CI job"]
fn extended_bounds_keep_the_safety_properties_for_equal_generation_claimants() {
    search(equal_generation_claimants, true, EXTENDED);
}

fn step(cluster: &Cluster, world: &World, step: Step) -> World {
    let mut open = Vec::new();
    cluster.actions(world, &mut open);
    assert!(open.contains(&step), "{step:?} is not open in {world:?}");
    cluster.next_state(world, step).unwrap()
}

fn delivery(world: &World, wanted: impl Fn(&Packet) -> bool) -> Step {
    let packet = world.network.iter().find(|packet| wanted(packet));
    Step::Deliver(packet.unwrap().clone())
}

#[test]
fn a_rival_entry_of_the_same_generation_is_not_counted_as_a_copy() {
    let cluster = Cluster {
        names: &["a", "b"],
        topology: topology(&["a", "b"], None),
        conflicting: true,
    };
    let mut world = cluster.init_states().remove(0);
    for next in [
        Step::Propose(0),
        Step::Propose(1),
        Step::Send(1, 0),
        Step::Fence(1),
        Step::Fence(1),
    ] {
        world = step(&cluster, &world, next);
    }
    let claim = delivery(&world, |packet| matches!(packet, Packet::Append(0, _)));
    world = step(&cluster, &world, claim);
    let fenced = world.receipts.iter().max().unwrap().clone();
    world = step(&cluster, &world, Step::Choose(0, Fence::Receipt(fenced)));
    world = step(&cluster, &world, Step::Send(0, 1));
    let copy = delivery(&world, |packet| matches!(packet, Packet::Append(1, _)));
    world = step(&cluster, &world, copy);
    let reply = delivery(&world, |packet| matches!(packet, Packet::Appended(0, _)));
    world = step(&cluster, &world, reply);

    assert_eq!(world.nodes[0].commit(), 2);
    assert_eq!(world.nodes[1].log(), world.nodes[0].log());
    assert_eq!(world.broken, BTreeSet::new());
}

#[test]
fn stale_append_reply_names_the_successor_before_its_first_heartbeat() {
    let cluster = three_data_voters();
    let mut world = cluster.init_states().remove(0);
    for next in [Step::Propose(0), Step::Kill(0), Step::Campaign(1)] {
        world = step(&cluster, &world, next);
    }
    let vote = delivery(&world, |packet| matches!(packet, Packet::Vote(2, _)));
    world = step(&cluster, &world, vote);
    let reply = delivery(&world, |packet| matches!(packet, Packet::Voted(1, _)));
    world = step(&cluster, &world, reply);
    world = step(&cluster, &world, Step::Start(0));
    world = step(&cluster, &world, Step::Send(0, 1));
    let probe = delivery(&world, |packet| matches!(packet, Packet::Append(1, _)));
    world = step(&cluster, &world, probe);
    let refused = delivery(&world, |packet| matches!(packet, Packet::Appended(0, _)));
    world = step(&cluster, &world, refused);
    assert_eq!(world.nodes[0].authority(), None);
    assert_eq!(world.nodes[0].redirect(), "b");
    assert_eq!(world.nodes[0].leader(), "a");
    assert!(world.nodes[0].propose(3).is_err());
    world = step(&cluster, &world, Step::Send(1, 0));
    let copy = delivery(&world, |packet| matches!(packet, Packet::Append(0, _)));
    world = step(&cluster, &world, copy);
    assert_eq!(world.nodes[0].leader(), "b");
    assert_eq!(world.nodes[0].log(), world.nodes[1].log());
    assert_eq!(world.broken, BTreeSet::new());
}
