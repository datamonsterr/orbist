use std::cell::RefCell;

use orbist_domain::tasks::{AttemptRef, TaskId};
use orbist_fleet::{
    AttemptId, Durable, Follower, Link, Replica, ReplicaError, Reply, Request, Topology,
};
use orbist_protocol::{NodeKey, PeerIdentity, Progress, TailnetId};
use orbist_store::{Change, Record as Stored, Scope, Store};

use super::{Action, Record, Unsupported, completed, execution};
use crate::{
    Sim,
    world::{FAILED, Follower as Peer},
};

const PROMOTION: &str = "promotion";

struct Duplicated(Peer);

impl Follower for Duplicated {
    fn id(&self) -> &str {
        self.0.id()
    }

    fn call(&self, request: Request) -> Option<Reply> {
        let first = self.0.call(request.clone());
        let _repeated = self.0.call(request);
        first
    }
}

struct Crashing<'a> {
    target: Peer,
    point: &'a str,
    held: RefCell<Option<Request>>,
}

impl Follower for Crashing<'_> {
    fn id(&self) -> &str {
        self.target.id()
    }

    fn call(&self, request: Request) -> Option<Reply> {
        match (&request, self.point) {
            (Request::Status, "before fence commit") => None,
            (Request::AcceptHandoff(_), "after fence commit") => {
                self.held.replace(Some(request));
                None
            }
            _ => self.target.call(request),
        }
    }
}

fn put(key: String, value: &str) -> Change {
    Change::Put(Stored {
        scope: Scope::Engine,
        key,
        updated_at: 0,
        value: value.into(),
    })
}

fn file_key(name: &str) -> String {
    format!("sim/file/{name}")
}

fn attempt(task: &str) -> AttemptRef {
    AttemptRef {
        task_id: TaskId(task.to_owned()),
        attempt_id: AttemptId("1".to_owned()),
    }
}

impl Sim {
    pub(super) fn vote(&mut self, device: &str, action: Action<'_>) -> Result<bool, Unsupported> {
        match action {
            Action::AdvanceTask(task, text) => {
                let progress = Progress {
                    stage: text.to_owned(),
                    text: text.to_owned(),
                    steps: None,
                };
                self.coordinator
                    .set_progress(&attempt(task), progress)
                    .map_err(|_| FAILED)?;
            }
            Action::Edit(name, content) if self.replicates(device) => {
                return self.replicated_edit(device, name, content);
            }
            Action::Launch(_) if self.replicates(device) && self.minority(device) => {
                return self.fenced_write(device, "sim/launch", "refused");
            }
            Action::Launch(task) if self.depends_on_unknown(task)? => {
                let mut journal = self.world.journal(device)?;
                orbist_engine::execution::queue(&mut journal, task).map_err(|_| FAILED)?;
            }
            Action::LoseRecord(gap) => self.lose(device, gap)?,
            Action::Fault("disk full") => {
                let home = self.home.clone();
                self.partition(&home, device);
            }
            Action::RaceElection(rival) => self.race(device, rival)?,
            Action::CrashAt(
                point @ ("before fence commit" | "after fence commit" | "before dispatch"),
            ) => self.world.crash_point = Some((device.to_owned(), point.to_owned())),
            Action::Handoff(target) if self.crashes_at(target) => {
                self.interrupted_handoff(target)?;
            }
            Action::Reconcile(PROMOTION) => self.resume_handoff(device)?,
            Action::Replay("old write" | "old order") => self.replay_stale(device)?,
            Action::Claim(_) => self.claim(device)?,
            Action::Invoke(_, "transfer") if self.world.faults.contains_key(device) => {}
            Action::Invoke(_, effect) if self.contested() => {
                self.world.held_claims.push(effect.to_owned());
            }
            Action::Replay(_) if self.contested() => {}
            Action::Replay(effect) if self.world.held_claims.iter().any(|held| held == effect) => {
                self.world.held_claims.retain(|held| held != effect);
                execution::invoke(&mut self.world, &self.coordinator, device, "t", effect)?;
            }
            Action::Select(target) if self.contested() => {
                self.world.chosen = Some(target.to_owned());
            }
            Action::Fence(loser) if self.world.chosen.as_deref() == Some(device) => {
                self.world.fence_off(device, loser)?;
                self.world.claims.clear();
                self.world.recover(device, true)?;
            }
            Action::Reconcile(effect) if self.world.voters() > 2 => {
                execution::settle(&mut self.world, device, effect)?;
                completed(&self.world, "t", effect)?;
            }
            Action::IdentityFault(fault) if self.world.voters() > 2 => {
                self.corrupt(device, fault)?;
            }
            Action::Fault("reorder votes" | "duplicate votes") | Action::Replay("vote") => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn voted(
        &self,
        device: &str,
        record: Record<'_>,
    ) -> Option<Result<Vec<String>, Unsupported>> {
        match record {
            Record::Progress(task) => self
                .coordinator
                .assignment(&attempt(task))
                .and_then(|assignment| assignment.progress.as_ref())
                .map(|progress| Ok(vec![progress.text.clone()])),
            Record::File(name) => match self.replicated_file(device, name) {
                Some(file) => Some(Ok(vec![file])),
                None if self.replicates(device) && !self.world.checkpoints.copied() => {
                    Some(Ok(Vec::new()))
                }
                None => None,
            },
            Record::Votes => self.cast(device).map(Ok),
            Record::Completed if device != self.home && self.world.voters() > 2 => self
                .confirmed(device)
                .map_or(None, |done| (!done.is_empty()).then_some(Ok(done))),
            Record::Held if !self.world.held_claims.is_empty() && device == self.home => {
                Some(Ok(self.world.held_claims.clone()))
            }
            _ => None,
        }
    }

    fn cast(&self, device: &str) -> Option<Vec<String>> {
        let replica = self.world.replica(device).ok()?;
        let election = replica.lock().election().cloned();
        election.map(|election| election.votes)
    }

    fn confirmed(&self, device: &str) -> Result<Vec<String>, Unsupported> {
        let writer = self.world.writer(device)?;
        let replica = self.world.replica(&writer)?;
        let records = replica.lock().records(Scope::Effects).map_err(|_| FAILED)?;
        Ok(records
            .into_iter()
            .filter(|record| !record.value["result"].is_null())
            .map(|record| record.key)
            .collect())
    }

    fn depends_on_unknown(&self, task: &str) -> Result<bool, Unsupported> {
        if !self.world.deposed(&self.home) {
            return Ok(false);
        }
        let criteria = orbist_engine::work::criteria(&self.coordinator, &TaskId(task.to_owned()))
            .map_err(|_| FAILED)?;
        let journal = self.world.journal(&self.home)?;
        orbist_engine::execution::awaits_outcome(&journal, &criteria).map_err(|_| FAILED)
    }

    fn replicates(&self, device: &str) -> bool {
        self.world.voters() > 1
            && self.world.replica(device).is_ok()
            && !self.world.checkpoints.has(device)
            && self.assigned_task(device).is_none()
    }

    fn minority(&self, device: &str) -> bool {
        self.world.voters() > 2 && !self.world.quorate(device)
    }

    fn fenced_write(&mut self, device: &str, key: &str, value: &str) -> Result<bool, Unsupported> {
        let written = self
            .world
            .journal(device)?
            .record(&[put(key.to_owned(), value)]);
        match written {
            Err(ReplicaError::Unreplicated | ReplicaError::NotLeader) if self.minority(device) => {
                self.world
                    .refusals
                    .entry(device.to_owned())
                    .or_default()
                    .push("fenced".to_owned());
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn replicated_edit(
        &mut self,
        device: &str,
        name: &str,
        content: &str,
    ) -> Result<bool, Unsupported> {
        self.fenced_write(device, &file_key(name), content)
    }

    fn replicated_file(&self, device: &str, name: &str) -> Option<String> {
        if self.world.checkpoints.has(device) {
            return None;
        }
        let replica = self.world.replica(device).ok()?;
        let records = replica.lock().records(Scope::Engine).ok()?;
        records
            .into_iter()
            .find(|record| record.key == file_key(name))
            .and_then(|record| record.value.as_str().map(str::to_owned))
    }

    fn lose(&mut self, device: &str, gap: &str) -> Result<(), Unsupported> {
        let replica = self.world.replica(device)?;
        let (kept, topology) = {
            let replica = replica.lock();
            let mut kept = Vec::new();
            for scope in [Scope::Log, Scope::Consensus] {
                kept.extend(replica.records(scope).map_err(|_| FAILED)?);
            }
            (kept, replica.topology().clone())
        };
        self.world
            .journal(&self.home)?
            .record(&[put(format!("sim/{gap}"), gap)])
            .map_err(|_| FAILED)?;
        self.world.lost = Some(gap.to_owned());
        self.rewind(device, kept, topology)
    }

    fn rewind(
        &mut self,
        device: &str,
        kept: Vec<Stored>,
        topology: Topology,
    ) -> Result<(), Unsupported> {
        let path = self.world.replica_directory(device)?.join("rewound.redb");
        let store = Store::open(&path).map_err(|_| FAILED)?;
        let changes: Vec<Change> = kept.into_iter().map(Change::Put).collect();
        store.apply(&changes).map_err(|_| FAILED)?;
        let link = Link::new(Replica::open(device, store, topology).map_err(|_| FAILED)?);
        let identity = self.identity_of(device)?;
        self.world.serve_again(device, identity, Some(link))
    }

    fn identity_of(&self, device: &str) -> Result<PeerIdentity, Unsupported> {
        self.world.peers.get(device).cloned().ok_or(FAILED)
    }

    fn race(&mut self, winner: &str, rival: &str) -> Result<(), Unsupported> {
        let nobody: &mut [Peer] = &mut [];
        let _outvoted = self.world.replica(rival)?.lock().campaign(nobody).is_err();
        let mut peers: Vec<Duplicated> = self
            .world
            .peers(winner)
            .into_iter()
            .rev()
            .map(Duplicated)
            .collect();
        self.world
            .replica(winner)?
            .lock()
            .campaign(&mut peers)
            .map_err(|_| FAILED)?;
        self.world.count_writers();
        Ok(())
    }

    fn crashes_at(&self, target: &str) -> bool {
        self.world
            .crash_point
            .as_ref()
            .is_some_and(|(device, _)| device == target)
    }

    fn interrupted_handoff(&mut self, target: &str) -> Result<(), Unsupported> {
        let Some((_, point)) = self.world.crash_point.take() else {
            return Err(FAILED);
        };
        let home = self.world.writer(&self.home)?;
        let mut follower = Crashing {
            target: self.world.follower(&home, target)?,
            point: &point,
            held: RefCell::new(None),
        };
        let outcome = self.world.replica(&home)?.lock().hand_off(&mut follower);
        self.world.receipt = follower.held.take();
        if point != "before fence commit" {
            self.world.authority_events.push(format!("fence:{home}"));
        }
        if point == "before dispatch" {
            outcome.map_err(|_| FAILED)?;
            self.world
                .authority_events
                .push(format!("activate:{target}"));
        }
        self.world.count_writers();
        self.kill(target);
        Ok(())
    }

    fn resume_handoff(&mut self, target: &str) -> Result<(), Unsupported> {
        if self
            .world
            .writers(target)
            .iter()
            .any(|writer| writer == target)
        {
            return Ok(());
        }
        let home = self.home.clone();
        let mut follower = self.world.follower(&home, target)?;
        if let Some(request) = self.world.receipt.take() {
            let Some(Reply::Accepted(true)) = follower.call(request) else {
                return Err(FAILED);
            };
        } else {
            self.world
                .replica(&home)?
                .lock()
                .hand_off(&mut follower)
                .map_err(|_| FAILED)?;
            self.world.authority_events.push(format!("fence:{home}"));
        }
        self.world
            .authority_events
            .push(format!("activate:{target}"));
        self.world.count_writers();
        Ok(())
    }

    fn replay_stale(&mut self, device: &str) -> Result<(), Unsupported> {
        let mut peers = self.world.peers(device);
        let outcome = self
            .world
            .replica(device)?
            .lock()
            .submit(&[put("sim/stale".to_owned(), device)], &mut peers);
        match outcome {
            Err(ReplicaError::NotLeader | ReplicaError::Unreplicated) => {
                self.world.refuse(device, "stale")
            }
            Ok(()) => Ok(()),
            Err(_) => Err(FAILED),
        }
    }

    fn claim(&mut self, device: &str) -> Result<(), Unsupported> {
        self.world.claims.insert(device.to_owned());
        if self.world.claims.len() < 2 {
            return Ok(());
        }
        let claimant = self
            .world
            .claims
            .iter()
            .find(|claimant| **claimant != self.home)
            .cloned()
            .ok_or(FAILED)?;
        let replica = self.world.replica(&self.home)?;
        let mut replica = replica.lock();
        let generation = replica.generation();
        replica
            .observe_claim(generation, &claimant)
            .map_err(|_| FAILED)
    }

    fn contested(&self) -> bool {
        self.world.claims.len() > 1
            && self
                .world
                .replica(&self.home)
                .is_ok_and(|replica| replica.lock().contested())
    }

    fn corrupt(&mut self, device: &str, fault: &str) -> Result<(), Unsupported> {
        let mut identity = self.identity_of(device)?;
        match fault {
            "wrong pin" => identity.node_key = NodeKey("node-impostor".to_owned()),
            "foreign tailnet" => identity.tailnet_id = TailnetId("other".to_owned()),
            "revoked" | "incompatible" => {
                self.world.excluded.insert(device.to_owned());
                return Ok(());
            }
            _ => return Err(Unsupported("identity fault")),
        }
        self.world.serve_again(device, identity, None)
    }
}
