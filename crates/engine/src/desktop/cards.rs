use orbist_domain::{projects::ProjectId, tasks::TaskId};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{CardKind, CardView};

use super::{Journal, Run, RunState};
use crate::{
    execution::{self, AgentError, Consent, Upgrade},
    work,
};

fn recovery_cards(
    home: &mut Coordinator,
    task: &TaskId,
    add: &mut impl FnMut(CardKind, &str, String),
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Read-only projection of held operations and restore results");
    if let Some(result) = super::restore::notice(home, &task.0)? {
        match result {
            super::restore::Restore::CheckoutBusy { at, runs } => add(
                CardKind::Attention,
                &format!("rewind/{at}"),
                format!(
                    "Checkout busy. In use by {}. Rewind the conversation only? Files will stay unchanged.",
                    runs.join(", ")
                ),
            ),
            super::restore::Restore::Copy(path) => add(
                CardKind::Evidence,
                "recovered",
                format!("Checkpoint restored separately to {path}"),
            ),
        }
    }
    let journal = Journal(home);
    for (id, action) in execution::pending_effects(&journal, &task.0)? {
        add(
            CardKind::Attention,
            &format!("effect/{id}"),
            format!(
                "Uncertain outcome for {}. Work is held. Reconcile to check the result without repeating the action.",
                super::scrubbed(&action)
            ),
        );
    }
    Ok(())
}

pub fn task_cards(
    home: &mut Coordinator,
    task: &TaskId,
    run: Option<&Run>,
) -> Result<Vec<CardView>, ReplicaError> {
    orbist_trace::skip!(
        "Read-only projection of existing holds and delivery records on every refresh"
    );
    let mut cards = Vec::new();
    let mut add = |kind, key: &str, lead: String| {
        cards.push(CardView {
            id: format!("{key}/{}", task.0),
            task: task.0.clone(),
            kind,
            update: lead.clone(),
            lead,
        });
    };

    recovery_cards(home, task, &mut add)?;
    let journal = Journal(home);
    let reason = execution::held_reason(&journal, &task.0)?;
    if reason.as_deref() == Some("spent") {
        add(
            CardKind::Attention,
            "allowance",
            "Allowance spent. Review account usage.".into(),
        );
    } else if let Some(reason) = reason
        && [
            Consent::Withheld,
            Consent::Denied,
            Consent::Timeout,
            Consent::Unavailable,
        ]
        .iter()
        .any(|c| c.to_string() == reason)
    {
        add(
            CardKind::Consent,
            "consent",
            format!("Operation held. Consent {reason}."),
        );
    }
    if execution::assignment(&journal, &task.0)?.is_some_and(|assignment| assignment.held) {
        add(CardKind::Attention, "pool", "Account pool on hold.".into());
    }
    if let Some(run) = run.filter(|run| run.state == RunState::Failed) {
        if let Some(attempt) = execution::tracked_attempt(&journal, &task.0)?
            && !attempt.finished
            && attempt.recovery_state == orbist_domain::recovery::RecoveryState::Interrupted
            && attempt.consecutive_recoveries >= orbist_domain::recovery::MAX_AUTO_RECOVERIES
        {
            let point = super::checkpoints::latest(home, run)?
                .and_then(|last| i64::try_from(last.captured_at).ok())
                .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
                .map_or_else(
                    || "No confirmed checkpoint.".into(),
                    |at| format!("Review checkpoint {at}."),
                );
            add(
                CardKind::Attention,
                "checkpoint",
                format!(
                    "Interrupted after {} automatic recoveries. {point} Retry to continue.",
                    attempt.consecutive_recoveries
                ),
            );
        } else if run.detail == AgentError::NoLogin.to_string() {
            add(
                CardKind::Attention,
                "login",
                "Sign in to an available account.".into(),
            );
        } else if run.detail == "Account exhausted. No eligible sibling." {
            add(CardKind::Attention, "exhausted", run.detail.clone());
        }
    }
    if let Ok(head) = work::mergeable(home, task) {
        add(CardKind::Merge, "merge", format!("Ready to merge {head}"));
    }
    if let Some(review) = work::review_view(home, task)?
        && let Some(evidence) = review.evidence
    {
        add(
            CardKind::Merge,
            "review",
            format!(
                "Independent review · {} · revision {}\n{}\n{}",
                task.0, review.revision, review.brief, evidence
            ),
        );
    }
    let checks = work::evidence(home, task)?;
    if !checks.is_empty() {
        add(CardKind::Evidence, "evidence", checks.join("\n"));
    }
    if let Some(delivery) = execution::forge::live::release(home, task)? {
        cards.push(delivery.card());
    }
    Ok(cards)
}

pub fn project_cards(
    home: &Coordinator,
    project: ProjectId,
) -> Result<Vec<CardView>, ReplicaError> {
    orbist_trace::skip!("Read-only projection of stored project drift cards");
    let mut cards = Vec::new();
    for drift in work::drifts(home, project)? {
        let cited = drift
            .readings
            .iter()
            .map(|reading| format!("{}={}", reading.location, reading.value))
            .collect::<Vec<_>>()
            .join(" ");
        cards.push(CardView {
            id: format!("drift/{}/{}", project.0, drift.setting),
            task: format!("project/{}", project.0),
            kind: CardKind::Drift,
            lead: format!("Spec drift in {}: {}", drift.setting, cited),
            update: cited,
        });
    }
    Ok(cards)
}

#[must_use]
pub fn upgrade_card(upgrade: &Upgrade) -> CardView {
    orbist_trace::skip!("Pure projection of the installed release notice");
    CardView {
        id: format!("upgrade/{}", upgrade.version),
        task: "global".into(),
        kind: CardKind::WhatsNew,
        update: upgrade.version.clone(),
        lead: std::iter::once(format!("What’s New in {}", upgrade.version))
            .chain(upgrade.highlights.iter().map(|change| change.title.clone()))
            .chain(std::iter::once(upgrade.notes_url.clone()))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}
