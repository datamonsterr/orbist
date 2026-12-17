use orbist_fleet::{Coordinator, ReplicaError};

use super::{Journal, RunState, accounts, fleet, host, runs};
use crate::{
    execution::{self, Allowance},
    journal,
};

pub type RouteDetails = Vec<(String, String)>;

pub fn latest_route(home: &mut Coordinator) -> Result<RouteDetails, ReplicaError> {
    orbist_trace::skip!("Read-only settings projection, never advances the router");
    let task = runs(home)?
        .into_iter()
        .max_by_key(|r| (r.started.max(r.ended), r.task.clone()))
        .map(|r| r.task);
    if let Some(task) = task {
        return route_details(home, &task);
    }
    for prefix in ["route-job/", "reservation/"] {
        if let Some(key) = journal::keys(home, prefix)?.last() {
            return route_details(home, &key[prefix.len()..]);
        }
    }
    Ok(Vec::new())
}

pub(super) fn local_model(
    home: &Coordinator,
    run: &super::Run,
) -> Result<Option<String>, ReplicaError> {
    orbist_trace::skip!(
        "Reads the model slot for the already selected login without advancing rotation"
    );
    let harness = execution::harness_for(&run.provider);
    if !matches!(
        harness,
        execution::Harness::Claude | execution::Harness::Codex
    ) {
        return Ok(None);
    }
    Ok(super::slots(home)?
        .into_iter()
        .filter(|slot| {
            !slot.vanished && slot.harness == harness && !slot.model.name.trim().is_empty()
        })
        .filter(|slot| slot.name == run.account || slot.name == "mate")
        .min_by_key(|slot| slot.name != run.account)
        .map(|slot| slot.model.name))
}

pub fn route_details(home: &mut Coordinator, task: &str) -> Result<RouteDetails, ReplicaError> {
    orbist_trace::skip!(
        "Read-only explanation of task routing, including sensitive account labels"
    );
    let run = host::run_of(home, task)?;
    let journal = Journal(home);
    let job = execution::route_job(&journal, task)?;
    let decision = execution::decide_route(&journal, task)?;
    let routed = execution::routed(&journal, task)?;
    let binding = execution::assignment(&journal, task)?;
    let hold = execution::held_reason(&journal, task)?;
    let wait = wait_reason(
        run.as_ref(),
        binding.as_ref(),
        decision.as_ref(),
        hold.as_deref(),
    );
    let account = run
        .as_ref()
        .map(|r| r.account.as_str())
        .filter(|a| !a.is_empty())
        .or_else(|| routed.as_ref()?.account.as_deref())
        .or_else(|| binding.as_ref()?.account.as_deref())
        .or_else(|| decision.as_ref().map(|d| d.account.as_str()));
    if account.is_none() && wait.is_none() && routed.is_none() && job.is_none() {
        return Ok(Vec::new());
    }
    let known = accounts(journal.0)?;
    let label = |id: &str| {
        known.iter().find(|a| a.sign_in.identity == id).map_or_else(
            || orbist_protocol::account::mask_account(id),
            |a| a.label.clone(),
        )
    };
    let stamp = execution::attempt_stamp(&journal, task)?;
    let model = stamp
        .as_ref()
        .map(|s| s.applied().model.as_str())
        .filter(|m| !m.is_empty())
        .or_else(|| Some(routed.as_ref()?.model.as_ref()?.name.as_str()))
        .or_else(|| {
            decision
                .as_ref()
                .filter(|d| Some(d.account.as_str()) == account)
                .map(|d| d.model.as_str())
        })
        .unwrap_or("Unknown");
    let allowance = certainty(&journal, account)?;
    let mut skipped = decision
        .as_ref()
        .map_or_else(Vec::new, |d| d.skipped.clone());
    if binding.as_ref().is_some_and(|a| a.cut_off) {
        skipped.push("Previous account cut off".into());
    }
    let mut details = vec![
        ("Task".into(), task.into()),
        ("Model".into(), model.into()),
        (
            "Account".into(),
            account.map_or_else(|| "Unassigned".into(), label),
        ),
        (
            "Skipped".into(),
            if skipped.is_empty() {
                "None".into()
            } else {
                skipped.join(", ")
            },
        ),
        ("Allowance".into(), allowance.into()),
        ("Waiting".into(), wait.unwrap_or("No").into()),
    ];
    if let Some(constraint) = wait.and_then(fleet::constraint) {
        details.push(("Constraint".into(), constraint.into()));
    }
    if let Some((id, model)) = decision.and_then(|d| d.comparison) {
        details.push(("Preview".into(), format!("{model} · {}", label(&id))));
    } else if job.is_none()
        && execution::routing_mode(&journal)?.as_deref() == Some("Preview")
        && let Some(run) = &run
        && let Some(model) = local_model(journal.0, run)?
    {
        details.push((
            "Preview".into(),
            format!("{model} · {}", label(&run.account)),
        ));
    }
    if let Some(job) = job {
        details.push(("Tier".into(), format!("{} · {}", job.level, job.stage)));
        if let Some(budget) = job.budget {
            details.push(("Budget".into(), budget.to_string()));
        }
    }
    details.push((
        "Availability weighting".into(),
        weighting(&journal, task)?.into(),
    ));
    if let Some(cache) = execution::limits::cache(&journal, task)? {
        let warm = cache.warm(&execution::limits::policy(&journal, task)?, host::now());
        details.push((
            "Prompt cache".into(),
            if warm {
                "warm".into()
            } else {
                format!("cold, estimated extra {} tokens", cache.input)
            },
        ));
    }
    Ok(details)
}

fn wait_reason<'a>(
    run: Option<&'a super::Run>,
    binding: Option<&'a execution::Assignment>,
    decision: Option<&execution::Decision>,
    hold: Option<&'a str>,
) -> Option<&'a str> {
    orbist_trace::skip!("Selects the applicable reason for an existing route");
    run.filter(|r| {
        matches!(
            r.state,
            RunState::Failed | RunState::Waiting | RunState::WaitingOnUser
        ) && !r.detail.is_empty()
    })
    .map(|r| r.detail.as_str())
    .or_else(|| {
        binding
            .filter(|a| a.held)
            .map(|a| a.blocked.as_deref().unwrap_or("Account pool on hold"))
    })
    .or(hold)
    .or_else(|| {
        decision
            .filter(|d| d.waiting_for_quota && run.is_none())
            .map(|_| "Waiting for quota")
    })
}

fn certainty(journal: &Journal<'_>, account: Option<&str>) -> Result<&'static str, ReplicaError> {
    orbist_trace::skip!("Projects time-aware allowance certainty for the account");
    Ok(if let Some(id) = account {
        match execution::standing(journal, id, super::host::now().saturating_mul(1000))?.allowance {
            Allowance::Unknown => "Unknown",
            Allowance::Stale(_) => "Stale",
            Allowance::Fresh(0) => "Exhausted",
            Allowance::Fresh(_) => "Known",
        }
    } else {
        "Unknown"
    })
}

fn weighting(journal: &Journal<'_>, task: &str) -> Result<&'static str, ReplicaError> {
    orbist_trace::skip!("Read-only projection of the long-job flag");
    let long: bool = journal::read(journal, &format!("long-job/{task}"))?.unwrap_or(false);
    Ok(if long {
        "Eligible with sufficient history"
    } else {
        "Off"
    })
}
