use std::time::Duration;

use crate::{Follower, Link, ReplicaError, Request};

const SILENCE: Duration = Duration::from_secs(15);
const STAGGER: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    Leading,
    Following,
    Elected(u64),
    Blocked,
}

#[derive(Debug, Default)]
pub struct Watchdog {
    heard: u64,
    quiet: Duration,
}

impl Watchdog {
    pub fn tick(
        &mut self,
        replica: &Link,
        peers: &mut [impl Follower],
        elapsed: Duration,
    ) -> Result<Tick, ReplicaError> {
        let link = replica;
        let mut replica = link.lock();
        if replica.authority().is_some() {
            self.quiet = Duration::ZERO;
            replica.replicate(peers)?;
            drop(replica);
            link.confirm(peers);
            return Ok(Tick::Leading);
        }
        if replica.heard() != self.heard {
            self.heard = replica.heard();
            self.quiet = Duration::ZERO;
            return Ok(Tick::Following);
        }
        let topology = replica.topology().clone();
        let Some(rank) = topology
            .data_voters
            .iter()
            .position(|voter| voter == replica.id())
        else {
            return Ok(Tick::Following);
        };
        self.quiet += elapsed;
        let patience = SILENCE + STAGGER * u32::try_from(rank).unwrap_or(u32::MAX);
        if self.quiet < patience || replica.contested() {
            return Ok(Tick::Following);
        }
        self.quiet = Duration::ZERO;
        let voters = topology.data_voters.len() + usize::from(topology.witness.is_some());
        let answered = peers
            .iter()
            .filter(|peer| {
                let ballots = topology.data_voters.iter().any(|voter| voter == peer.id())
                    || topology.witness.as_deref() == Some(peer.id());
                ballots && peer.call(Request::Status).is_some()
            })
            .count();
        if (answered + 1) * 2 <= voters {
            orbist_trace::event!("fleet.quorum_lost", "voters": voters, "available": answered + 1);
            return Ok(Tick::Blocked);
        }
        match replica.campaign(peers) {
            Ok(generation) => Ok(Tick::Elected(generation)),
            Err(ReplicaError::Blocked(_)) => Ok(Tick::Blocked),
            Err(error) => Err(error),
        }
    }
}
