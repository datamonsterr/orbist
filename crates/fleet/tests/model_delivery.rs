use std::collections::BTreeSet;

use orbist_fleet::delivery::{on_offer, on_withdrawal};
use orbist_protocol::AttemptState;
use stateright::{Checker, Model, Property};

const ONCE: &str = "an attempt starts at most once";
const STAYS: &str = "a withdrawn attempt never runs again";
const KEPT: &str = "a completed result survives a late withdrawal";
const STOPS: &str = "a withdrawal can stop a running attempt";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Packet {
    Offer,
    Withdraw,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Seen {
    Withdrawal,
    Completion,
    Stop,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct World {
    held: Option<AttemptState>,
    network: BTreeSet<Packet>,
    moved: bool,
    starts: u8,
    seen: BTreeSet<Seen>,
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Offer,
    Move,
    Deliver(Packet),
    Duplicate(Packet),
    Drop(Packet),
    Finish,
}

struct Delivery;

fn deliver(world: &mut World, packet: Packet) {
    let next = match packet {
        Packet::Offer => on_offer(world.held.as_ref()),
        Packet::Withdraw => on_withdrawal(world.held.as_ref()),
    };
    if packet == Packet::Withdraw {
        world.seen.insert(Seen::Withdrawal);
    }
    let Some(next) = next else {
        return;
    };
    if next == AttemptState::Running {
        world.starts = world.starts.saturating_add(1).min(2);
    }
    if world.held == Some(AttemptState::Running) && packet == Packet::Withdraw {
        world.seen.insert(Seen::Stop);
    }
    world.held = Some(next);
}

impl Model for Delivery {
    type State = World;
    type Action = Step;

    fn init_states(&self) -> Vec<World> {
        vec![World::default()]
    }

    fn actions(&self, world: &World, actions: &mut Vec<Step>) {
        actions.push(if world.moved { Step::Move } else { Step::Offer });
        if !world.moved {
            actions.push(Step::Move);
        }
        for &packet in &world.network {
            actions.extend([
                Step::Deliver(packet),
                Step::Duplicate(packet),
                Step::Drop(packet),
            ]);
        }
        if world.held == Some(AttemptState::Running) {
            actions.push(Step::Finish);
        }
    }

    fn next_state(&self, last: &World, step: Step) -> Option<World> {
        let mut world = last.clone();
        match step {
            Step::Offer => {
                world.network.insert(Packet::Offer);
            }
            Step::Move => {
                world.moved = true;
                world.network.insert(Packet::Withdraw);
            }
            Step::Deliver(packet) => {
                world.network.remove(&packet);
                deliver(&mut world, packet);
            }
            Step::Duplicate(packet) => deliver(&mut world, packet),
            Step::Drop(packet) => {
                world.network.remove(&packet);
            }
            Step::Finish => {
                world.seen.insert(Seen::Completion);
                world.held = Some(AttemptState::Completed {
                    output: "done".to_owned(),
                });
            }
        }
        Some(world)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::always(ONCE, |_, world: &World| world.starts <= 1),
            Property::always(STAYS, |_, world: &World| {
                !world.seen.contains(&Seen::Withdrawal) || world.held != Some(AttemptState::Running)
            }),
            Property::always(KEPT, |_, world: &World| {
                !world.seen.contains(&Seen::Completion)
                    || matches!(world.held, Some(AttemptState::Completed { .. }))
            }),
            Property::sometimes(STOPS, |_, world: &World| world.seen.contains(&Seen::Stop)),
        ]
    }
}

#[test]
fn moving_an_attempt_keeps_the_delivery_properties() {
    Delivery.checker().spawn_bfs().join().assert_properties();
}
