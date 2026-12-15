use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use orbist_domain::tasks::TaskId;
use orbist_engine::{
    execution::{Blocked, interrupted_point, save_point},
    work,
};
use orbist_fleet::{
    Coordinator, Follower, HomeMove, MoveStatus, MoveStep, Reply, Request, StartupPhase,
};
use orbist_protocol::{DeviceControl, Role};

use super::{Action, Record, Unsupported, movement};
use crate::{
    Sim,
    world::{FAILED, Follower as Peer, MOVE, Scratch},
};

const SHIPPED_VERSION: &str = "v1";
const CONSENTS: [&str; 2] = ["transfer secrets", "approve devices"];

#[derive(Default)]
pub(crate) struct State {
    worktrees: BTreeMap<String, Scratch>,
    move_fault: BTreeMap<String, String>,
    move_crash: Option<(String, String)>,
    failed_move: Option<String>,
    updating: BTreeSet<String>,
    interrupted: BTreeMap<String, String>,
    fenced: BTreeMap<String, String>,
    boundary: BTreeMap<String, String>,
    resumes: BTreeMap<(String, String), String>,
}

struct Failing<'a> {
    target: Peer,
    fault: &'a str,
}

impl Follower for Failing<'_> {
    fn id(&self) -> &str {
        self.target.id()
    }

    fn call(&self, _request: Request) -> Option<Reply> {
        (self.fault != "peer lost").then(|| Reply::Staged(Some(self.fault.to_owned())))
    }
}

impl State {
    pub(super) fn worktree(&self, device: &str) -> Option<&Path> {
        self.worktrees.get(device).map(Scratch::path)
    }
}

impl Sim {
    pub(super) fn connect(
        &mut self,
        device: &str,
        action: Action<'_>,
    ) -> Result<bool, Unsupported> {
        match action {
            Action::Attach("window" | "cli" | "helper" | "remote view" | "iOS" | "Android")
            | Action::SignIn(_, "cancel")
            | Action::Fault("lose start receipt") => {}
            Action::Edit(name, content) if self.holds_worktree(device) => {
                self.edit_worktree(device, name, content)?;
            }
            Action::MoveTask(task, worker) => self.move_live(task, worker)?,
            Action::Fault(fault @ ("rejected" | "cancelled" | "peer lost" | "disk full")) => {
                self.world
                    .devices
                    .move_fault
                    .insert(device.to_owned(), fault.to_owned());
                return Ok(fault != "disk full");
            }
            Action::MoveHome(target) => self.move_home(target)?,
            Action::CrashAt(point @ ("before transfer" | "after fence" | "after activation")) => {
                self.world.devices.move_crash = Some((device.to_owned(), point.to_owned()));
            }
            Action::Reconcile("move") => self.resume_move()?,
            Action::AdvanceMove(phase @ ("checking" | "installing" | "cloning" | "starting")) => {
                self.advance_receiver(phase)?;
            }
            Action::ManualRecovery(proof) => self.take_over_manually(device, proof)?,
            Action::Update(worker, _) if self.world.faults.contains_key(&self.home) => {
                self.refuse_install(worker)?;
            }
            Action::Update(worker, version) => {
                let key = self.node_key(worker)?;
                self.coordinator
                    .order_control(
                        &key,
                        DeviceControl::Update {
                            version: version.to_owned(),
                        },
                    )
                    .map_err(|_| FAILED)?;
                self.world.devices.updating.insert(worker.to_owned());
            }
            Action::CrashAt(point @ ("download" | "copy" | "install")) => {
                self.world
                    .devices
                    .interrupted
                    .insert(device.to_owned(), point.to_owned());
            }
            Action::Place(task, machine) if device != self.home => {
                self.place_from(device, task, machine)?;
            }
            Action::ReleaseUnstarted(task, worker) => self.release_unstarted(task, worker)?,
            Action::Fault(boundary @ ("safe checkpoint" | "uncertain effect"))
                if self.world.orders.is_empty() =>
            {
                self.world
                    .devices
                    .boundary
                    .insert(device.to_owned(), boundary.to_owned());
            }
            Action::RetryOn(task, worker) => self.retry_on(task, worker)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn place_from(&mut self, device: &str, task: &str, machine: &str) -> Result<(), Unsupported> {
        let heard = |sim: &Sim| sim.world.refusals.get(&sim.home).map_or(0, Vec::len);
        let before = heard(self);
        self.launch(task, Some(machine))?;
        let Some(refusals) = self.world.refusals.get_mut(&self.home) else {
            return Ok(());
        };
        let fresh = refusals.split_off(before);
        self.world
            .refusals
            .entry(device.to_owned())
            .or_default()
            .extend(fresh);
        Ok(())
    }

    fn release_unstarted(&mut self, task: &str, worker: &str) -> Result<(), Unsupported> {
        let key = self.node_key(worker)?;
        let held = self
            .coordinator
            .assignments()
            .find(|(attempt, held)| attempt.task_id.0 == task && held.node == key)
            .map(|(attempt, _)| attempt.clone())
            .ok_or(FAILED)?;
        self.coordinator
            .release_unoffered(&key, &held)
            .map_err(|_| FAILED)
    }

    fn retry_on(&mut self, task: &str, worker: &str) -> Result<(), Unsupported> {
        let current = self.world.assigned.get(task).cloned().ok_or(FAILED)?;
        if !self.world.connected(&current, &self.home) {
            return Ok(());
        }
        match self
            .world
            .devices
            .boundary
            .get(&current)
            .map(String::as_str)
        {
            Some("safe checkpoint") => {
                let mut journal = self.world.journal(&self.world.home)?;
                save_point(&mut journal, task, "checkpoint").map_err(|_| FAILED)?;
                let point = interrupted_point(&journal, task).map_err(|_| FAILED)?;
                if !self.move_task_to(task, worker)? {
                    return Ok(());
                }
                self.world
                    .devices
                    .resumes
                    .insert((worker.to_owned(), task.to_owned()), point);
            }
            Some("uncertain effect") => self.world.held_claims.push(task.to_owned()),
            _ => {}
        }
        Ok(())
    }

    fn move_task_to(&mut self, task: &str, worker: &str) -> Result<bool, Unsupported> {
        let key = self.node_key(worker)?;
        match work::move_task(&mut self.coordinator, &TaskId(task.to_owned()), &key) {
            Ok(()) => {
                self.world
                    .assigned
                    .insert(task.to_owned(), worker.to_owned());
                Ok(true)
            }
            Err(reason @ Blocked::Held(_)) => {
                self.world.refuse(&self.home, &reason.to_string())?;
                Ok(false)
            }
            Err(_) => Err(FAILED),
        }
    }

    fn refuse_install(&mut self, worker: &str) -> Result<(), Unsupported> {
        let home = self.home.clone();
        let claimed = self.claimed(&home)?;
        let pinned = self.coordinator.identity();
        let reason = if claimed.tailnet_id != pinned.tailnet_id {
            "foreign tailnet"
        } else if claimed.node_key != pinned.node_key {
            "wrong pin"
        } else {
            return Err(FAILED);
        };
        self.world
            .refusals
            .entry(worker.to_owned())
            .or_default()
            .push(reason.to_owned());
        Ok(())
    }

    pub(super) fn keep_file(
        &mut self,
        device: &str,
        action: Action<'_>,
    ) -> Result<bool, Unsupported> {
        let Action::Edit(name, content) = action else {
            return Ok(false);
        };
        if self.world.checkpoints.has(device) || self.role(device) != Some(Role::Worker) {
            return Ok(false);
        }
        self.edit_worktree(device, name, content)?;
        Ok(true)
    }

    fn holds_worktree(&self, device: &str) -> bool {
        device != self.home
            && self.world.orders.is_empty()
            && !self.world.folders.contains_key(device)
            && !self.world.checkpoints.has(device)
            && self.world.assigned.values().any(|worker| worker == device)
    }

    fn edit_worktree(
        &mut self,
        device: &str,
        name: &str,
        content: &str,
    ) -> Result<(), Unsupported> {
        if !self.world.devices.worktrees.contains_key(device) {
            self.world
                .devices
                .worktrees
                .insert(device.to_owned(), Scratch::new()?);
        }
        let root = self.world.devices.worktrees[device].path().to_owned();
        fs::write(root.join(name), content).map_err(|_| FAILED)?;
        if self.world.connected(device, &self.home) {
            self.keep_copy(&root)?;
        }
        Ok(())
    }

    fn move_live(&mut self, task: &str, worker: &str) -> Result<(), Unsupported> {
        if !self.move_task_to(task, worker)? {
            return Ok(());
        }
        let directory = Scratch::new()?;
        self.restore_kept(directory.path())?;
        self.world
            .devices
            .worktrees
            .insert(worker.to_owned(), directory);
        Ok(())
    }

    fn move_home(&mut self, target: &str) -> Result<(), Unsupported> {
        let home = self.home.clone();
        self.heal(&home, target);
        self.world.start_move(target)?;
        self.world.prompts.extend(CONSENTS.map(str::to_owned));
        if let Some(fault) = self.world.devices.move_fault.remove(target) {
            return self.fail_move(target, &fault);
        }
        let Some((side, point)) = self.world.devices.move_crash.take() else {
            return Ok(());
        };
        if point != "before transfer" {
            self.world.drive_move(|_| false)?;
        }
        if point == "after activation" {
            self.world.activate_home(target)?;
        }
        self.kill(&side);
        Ok(())
    }

    fn fail_move(&mut self, target: &str, fault: &str) -> Result<(), Unsupported> {
        let home = self.home.clone();
        let mut moving = self.world.home_move(&home)?;
        let mut journal = self.world.journal(&home)?;
        if fault == "cancelled" {
            moving.cancel(&mut journal).map_err(|_| FAILED)?;
        } else {
            let mut follower = Failing {
                target: self.world.follower(&home, target)?,
                fault,
            };
            if moving
                .drive(&mut journal, &mut follower, &[], self.now)
                .is_ok()
            {
                return Err(FAILED);
            }
        }
        self.world.devices.failed_move = Some(fault.to_owned());
        Ok(())
    }

    fn resume_move(&mut self) -> Result<(), Unsupported> {
        let moving = self.world.home_move(&self.home)?;
        if !self.world.deposed(&moving.source) {
            self.world.drive_move(|_| false)?;
        }
        if self.world.home_move(&moving.target)?.status == MoveStatus::Active {
            self.world.activate_home(&moving.target)?;
        }
        let home = self.home.clone();
        self.world
            .service
            .apply(&home, &format!("activate:{}", moving.target));
        Ok(())
    }

    fn advance_receiver(&mut self, wanted: &str) -> Result<(), Unsupported> {
        let mut moving = self.world.home_move(&self.home)?;
        let mut journal = self.world.journal(&moving.source)?;
        let phase = [
            StartupPhase::Checking,
            StartupPhase::Installing,
            StartupPhase::Cloning,
            StartupPhase::Starting,
        ]
        .into_iter()
        .find(|phase| movement::phase(*phase) == wanted)
        .ok_or(FAILED)?;
        moving
            .advance(&mut journal, MoveStep::Startup, Some(phase))
            .map_err(|_| FAILED)
    }

    fn take_over_manually(&mut self, device: &str, proof: &str) -> Result<(), Unsupported> {
        let confirmed = proof == "confirmed";
        let home = self.home.clone();
        if confirmed && !self.world.running(&home) {
            self.world.fence_off(device, &home)?;
        }
        self.world.recover(device, confirmed)?;
        if !confirmed {
            self.world
                .refusals
                .entry(device.to_owned())
                .or_default()
                .push(proof.to_owned());
        } else if self.world.writers(device) == [device] {
            self.world.devices.fenced.insert(device.to_owned(), home);
        }
        Ok(())
    }

    pub(crate) fn report_interrupted_update(&mut self, name: &str) {
        let Some(point) = self.world.devices.interrupted.get(name).cloned() else {
            return;
        };
        if let Ok(device) = self.device_mut(name)
            && let Some(order) = device.take_control()
        {
            device.report_control(order.id, Some(format!("interrupted during {point}")));
            self.world.devices.interrupted.remove(name);
        }
    }

    pub(super) fn connected_record(
        &self,
        device: &str,
        record: Record<'_>,
    ) -> Option<Result<Vec<String>, Unsupported>> {
        self.viewer_record(device, record)
            .or_else(|| self.device_record(device, record))
            .or_else(|| self.copied_record(device, record))
    }

    fn device_record(
        &self,
        device: &str,
        record: Record<'_>,
    ) -> Option<Result<Vec<String>, Unsupported>> {
        let devices = &self.world.devices;
        match record {
            Record::File(name) => devices.worktrees.get(device).map(|worktree| {
                Ok(fs::read_to_string(worktree.path().join(name))
                    .ok()
                    .into_iter()
                    .collect())
            }),
            Record::Owner(task) if self.world.orders.is_empty() => self
                .world
                .assigned
                .get(task)
                .map(|worker| Ok(vec![worker.clone()])),
            Record::Steps => Some(self.world.home_move(device).map(|moving| steps(&moving))),
            Record::Paired(name) => Some(self.paired(device, name)),
            Record::Recovery("move") => devices
                .failed_move
                .as_ref()
                .map(|fault| Ok(vec![fault.clone(), "retry".to_owned()])),
            Record::Recovery("update") if !devices.updating.is_empty() => Some(self.retries()),
            Record::Version if devices.updating.contains(device) => {
                Some(Ok(vec![SHIPPED_VERSION.to_owned()]))
            }
            Record::Writers if devices.failed_move.is_some() && device != self.home => {
                let mut own = self.world.writers(device);
                own.retain(|writer| writer == device);
                Some(Ok(own))
            }
            Record::Accounts if self.world.orders.is_empty() => {
                let local: Vec<String> = self
                    .world
                    .signed_in
                    .iter()
                    .filter(|(machine, _)| machine == device)
                    .map(|(_, account)| account.clone())
                    .collect();
                (!local.is_empty()).then_some(Ok(local))
            }
            Record::Resumes(task) => devices
                .resumes
                .get(&(device.to_owned(), task.to_owned()))
                .map(|point| Ok(vec![point.clone()])),
            Record::Attempts if !self.world.batch.is_empty() => Some(Ok(self.batch_attempts())),
            Record::Fenced => devices
                .fenced
                .get(device)
                .map(|prior| Ok(vec![prior.clone()])),
            _ => None,
        }
    }

    fn batch_attempts(&self) -> Vec<String> {
        let dispatched = self.world.orders.iter().map(|(_, order)| {
            let attempt = &order.attempt;
            format!("{}:{}", attempt.task_id.0, attempt.attempt_id.0)
        });
        let queued = self
            .world
            .waiting
            .iter()
            .map(|(task, _)| format!("{task}:1"));
        dispatched.chain(queued).collect()
    }

    fn paired(&self, viewer: &str, name: &str) -> Result<Vec<String>, Unsupported> {
        let peer = |name: &str| self.world.peers.get(name).cloned().ok_or(FAILED);
        let address = ([100, 64, 0, 1], 4100).into();
        let replicated = Coordinator::restore(peer(viewer)?, address, self.world.journal(viewer)?)
            .map_err(|_| FAILED)?;
        Ok(replicated
            .confirms(&peer(name)?)
            .is_ok()
            .then(|| "trusted".to_owned())
            .into_iter()
            .collect())
    }

    fn retries(&self) -> Result<Vec<String>, Unsupported> {
        for worker in &self.world.devices.updating {
            let known = self
                .coordinator
                .control(&self.node_key(worker)?)
                .map_err(|_| FAILED)?;
            if known.is_some_and(|known| known.state != orbist_fleet::ControlState::Done) {
                return Ok(vec!["retry".to_owned()]);
            }
        }
        Ok(Vec::new())
    }
}

fn steps(moving: &HomeMove) -> Vec<String> {
    debug_assert_eq!(moving.id, MOVE);
    MoveStep::ALL
        .into_iter()
        .map(|step| movement::stage(step).to_owned())
        .collect()
}
