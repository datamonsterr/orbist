use orbist_domain::projects::NavigationTarget;
use orbist_fleet::{Cleanup, Coordinator, Identity, Job, MemberStatus, Processes, ReplicaError};
use orbist_protocol::NodeKey;
use orbist_store::Scope;
use serde::Deserialize;
use std::collections::BTreeMap;

use super::catalog::Ledger;
use super::{Journal, projects};
use crate::{
    execution::{self, Routed},
    journal,
    work::{self, Task},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub node: NodeKey,
    pub status: MemberStatus,
}

#[derive(Deserialize)]
struct Keyed {
    id: NodeKey,
}

pub fn members(home: &Coordinator) -> Result<Vec<Member>, ReplicaError> {
    Ok(home
        .records(Scope::Devices)?
        .into_iter()
        .filter_map(|record| serde_json::from_value::<Keyed>(record.value).ok())
        .filter_map(|keyed| {
            let status = home.status(&keyed.id, home.now())?;
            (status.liveness != orbist_fleet::Liveness::Revoked).then_some(Member {
                node: keyed.id,
                status,
            })
        })
        .collect())
}

pub fn jobs(home: &Coordinator) -> Result<Vec<Job>, ReplicaError> {
    journal::list(home, "job/")
}

pub fn remove_job(home: &mut Coordinator, scope: &str, pid: u32) -> Result<(), ReplicaError> {
    home.commit_with(None, &[journal::delete(format!("job/{scope}/{pid}"))])
        .map_err(|_| ReplicaError::Unreplicated)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HostProcesses;

#[cfg(target_os = "linux")]
fn command_line(pid: u32) -> String {
    orbist_trace::skip!("Command lines can contain private arguments");
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .unwrap_or_default()
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(target_os = "linux")]
fn linux_process_identity(pid: u32) -> Option<Identity> {
    orbist_trace::skip!("Reads /proc metadata for a registered process ID");
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let close = stat.rfind(')')?;
    let started = stat
        .get(close + 1..)?
        .split_whitespace()
        .nth(19)?
        .parse::<u64>()
        .ok()?;
    let own = (pid != std::process::id()).then(|| command_line(std::process::id()));
    let mut cmdline = String::new();
    for _ in 0..50 {
        cmdline = command_line(pid);
        if !cmdline.is_empty() && own.as_ref() != Some(&cmdline) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let command = if cmdline.is_empty() {
        let open = stat.find('(')?;
        stat.get(open + 1..close)?.to_owned()
    } else {
        cmdline
    };
    Some(Identity { started, command })
}

#[cfg(all(unix, not(target_os = "linux")))]
fn unix_process_identity(pid: u32) -> Option<Identity> {
    use sha2::{Digest, Sha256};

    orbist_trace::skip!("Reads ps metadata for a registered process ID");
    let pid_text = pid.to_string();
    let started_out = std::process::Command::new("ps")
        .args(["-p", &pid_text, "-o", "lstart="])
        .output()
        .ok()?;
    if !started_out.status.success() {
        return None;
    }
    let started_raw = String::from_utf8_lossy(&started_out.stdout);
    let started_trimmed = started_raw.trim();
    if started_trimmed.is_empty() {
        return None;
    }
    let command_out = std::process::Command::new("ps")
        .args(["-p", &pid_text, "-o", "command="])
        .output()
        .ok()?;
    if !command_out.status.success() {
        return None;
    }
    let command = String::from_utf8_lossy(&command_out.stdout)
        .trim()
        .to_owned();
    if command.is_empty() {
        return None;
    }
    let digest = Sha256::digest(started_trimmed.as_bytes());
    let mut head = [0_u8; 8];
    head.copy_from_slice(&digest[..8]);
    Some(Identity {
        started: u64::from_le_bytes(head),
        command,
    })
}

impl Processes for HostProcesses {
    fn identity(&self, pid: u32) -> Option<Identity> {
        orbist_trace::skip!("Queries host process identity before scoped cleanup");
        #[cfg(target_os = "linux")]
        {
            linux_process_identity(pid)
        }
        #[cfg(all(unix, not(target_os = "linux")))]
        {
            unix_process_identity(pid)
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            None
        }
    }

    fn terminate(&mut self, pid: u32) -> bool {
        orbist_trace::skip!("Sends termination signal to a verified registered process");
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process};
            i32::try_from(pid)
                .ok()
                .and_then(Pid::from_raw)
                .is_some_and(|target| kill_process(target, Signal::TERM).is_ok())
        }
        #[cfg(windows)]
        {
            std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string()])
                .status()
                .is_ok_and(|status| status.success())
        }
    }
}

pub fn check_jobs(
    home: &mut Coordinator,
    scope: &str,
    pid: u32,
    processes: &mut impl Processes,
) -> Result<Cleanup, ReplicaError> {
    let cleanup = orbist_fleet::cleanup_matching(&mut Journal(home), processes, scope, Some(pid))?;
    orbist_trace::event!(
        "jobs.check",
        "terminated": cleanup.terminated.len(),
        "unresolved": cleanup.unresolved.len(),
    );
    Ok(cleanup)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostKind {
    Reported,
    Estimated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spend {
    pub account: String,
    pub charge: String,
    pub cost: u64,
    pub at: Option<u64>,
    pub money: Option<u64>,
    pub cost_kind: Option<CostKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyUsage {
    pub day: u64,
    pub tokens: u64,
    pub money: Option<u64>,
    pub reported_money: Option<u64>,
    pub estimated_money: Option<u64>,
}

const DAY: u64 = 86_400_000;

pub fn usage_by_day(home: &Coordinator) -> Result<Vec<DailyUsage>, ReplicaError> {
    orbist_trace::skip!("Read-only daily usage aggregation for desktop views");
    let mut days = BTreeMap::<u64, DailyUsage>::new();
    for spend in spends(home)? {
        let Some(at) = spend.at else { continue };
        let used = days.entry(at / DAY).or_insert(DailyUsage {
            day: at / DAY,
            tokens: 0,
            money: None,
            reported_money: None,
            estimated_money: None,
        });
        used.tokens = used.tokens.saturating_add(spend.cost);
        if let Some(money) = spend.money {
            used.money = Some(used.money.unwrap_or_default().saturating_add(money));
            match spend.cost_kind {
                Some(CostKind::Reported) => {
                    used.reported_money = Some(
                        used.reported_money
                            .unwrap_or_default()
                            .saturating_add(money),
                    );
                }
                Some(CostKind::Estimated) | None => {
                    used.estimated_money = Some(
                        used.estimated_money
                            .unwrap_or_default()
                            .saturating_add(money),
                    );
                }
            }
        }
    }
    Ok(days.into_values().collect())
}

pub fn spends(home: &Coordinator) -> Result<Vec<Spend>, ReplicaError> {
    orbist_trace::skip!("Read-only usage spend listing for desktop views");
    Ok(journal::entries::<Ledger>(home, "quota/")?
        .into_iter()
        .flat_map(|(key, ledger)| {
            let account = key.trim_start_matches("quota/").to_owned();
            let stamps = ledger.stamps;
            ledger
                .charges
                .into_iter()
                .zip(ledger.costs)
                .map(move |(charge, cost)| {
                    let stamp = stamps.get(&charge).copied();
                    let (money, cost_kind) = match stamp {
                        Some(stamp) => match (stamp.reported_money(), stamp.estimated_money()) {
                            (Some(reported), _) => (Some(reported), Some(CostKind::Reported)),
                            (None, Some(estimated)) => (Some(estimated), Some(CostKind::Estimated)),
                            (None, None) => (None, None),
                        },
                        None => (None, None),
                    };
                    Spend {
                        account: account.clone(),
                        at: stamp.map(|stamp| stamp.at),
                        money,
                        cost_kind,
                        charge,
                        cost,
                    }
                })
        })
        .collect())
}

#[derive(Debug, Clone)]
pub struct Trace {
    pub task: Task,
    pub routed: Option<Routed>,
    pub evidence: Vec<String>,
    pub tokens: u64,
    pub duration_ms: u64,
    pub finished: bool,
}

pub fn traces(home: &mut Coordinator) -> Result<Vec<Trace>, ReplicaError> {
    orbist_trace::skip!("Read-only aggregation of task traces for the Observe view");
    let spent = spends(home)?;
    let finished = work::finished_tasks(home)?;
    let runs = super::runs(home)?;
    let mut targets = vec![NavigationTarget::Global];
    targets.extend(
        projects(home)?
            .into_iter()
            .map(|project| NavigationTarget::Project(project.id)),
    );
    let mut traces = Vec::new();
    for target in targets {
        for task in work::tasks(home, target)? {
            let routed = execution::routed(&Journal(home), &task.id.0)?;
            let evidence = work::evidence(home, &task.id)?;
            let tokens: u64 = spent
                .iter()
                .filter(|spend| spend.charge == task.id.0)
                .map(|spend| spend.cost)
                .sum();
            let finished = finished.contains(&task.id.0);
            let turns = super::turns(home, &task.id.0)?;
            let turn_ms: u64 = turns
                .iter()
                .map(|turn| {
                    if turn.duration_ms > 0 {
                        turn.duration_ms
                    } else {
                        turn.calls
                            .iter()
                            .map(|call| call.duration_ms)
                            .fold(0_u64, u64::saturating_add)
                    }
                })
                .fold(0_u64, u64::saturating_add);
            let run_ms = runs
                .iter()
                .find(|run| run.task == task.id.0 && run.ended > run.started)
                .map_or(0, |run| {
                    run.ended.saturating_sub(run.started).saturating_mul(1000)
                });
            let duration_ms = if turn_ms > 0 { turn_ms } else { run_ms };
            if routed.is_none()
                && evidence.is_empty()
                && tokens == 0
                && !finished
                && turns.is_empty()
            {
                continue;
            }
            traces.push(Trace {
                task,
                routed,
                evidence,
                tokens,
                duration_ms,
                finished,
            });
        }
    }
    Ok(traces)
}
