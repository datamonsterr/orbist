use gpui::{AnyElement, Context, IntoElement, ParentElement};
use orbist_protocol::fleet::{Action, Attempt, Participation, Placement, Proposal, View, Worker};

use super::{Shell, divided, outline, row, section, segmented, switch, titled};
use crate::{
    pages::Intent,
    sources::{fleet_time, worker_exclusions},
};

fn button(subject: &str, label: &str, action: Action, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("button only builds view elements from current state and changes nothing");
    outline(
        format!("{subject}: {label}"),
        label.to_owned(),
        Intent::Fleet(action),
        cx,
    )
    .into_any_element()
}

pub(super) fn placement(view: &View, id: u64, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    orbist_trace::skip!(
        "placement only builds view elements from current state and changes nothing"
    );
    let Some(project) = view.projects.iter().find(|p| p.id == id) else {
        return vec![];
    };
    let title = tr!("Maintain living spec");
    let mut rows = vec![
        row(title)
            .child(titled(title, ""))
            .child(switch(
                title,
                project.living_spec,
                Intent::Fleet(Action::LivingSpec {
                    project: id,
                    enabled: !project.living_spec,
                }),
                cx,
            ))
            .into_any_element(),
    ];
    if project.local_only {
        rows.push(
            row(tr!("This computer"))
                .child(titled(
                    tr!("This computer"),
                    tr!("Folders without Git stay on one computer"),
                ))
                .into_any_element(),
        );
        return rows;
    }
    let mut choices = vec![
        (tr!("Auto").to_owned(), Placement::Auto),
        (tr!("This computer").to_owned(), Placement::Here),
    ];
    let now = fleet_time();
    let mut exclusions = Vec::new();
    for worker in &view.workers {
        let reasons = worker_exclusions(worker, now);
        let reason = if let Some(reason) = reasons.first() {
            rust_i18n::t!(*reason).into_owned()
        } else if !worker.projects.contains(&id) {
            tr!("Approve a Git project and provider on the worker.").to_owned()
        } else {
            choices.push((worker.name.clone(), Placement::Worker(worker.id.clone())));
            continue;
        };
        exclusions.push(
            row(format!("{} · {reason}", worker.name))
                .child(titled(worker.name.clone(), reason))
                .into_any_element(),
        );
    }
    let selected = choices.iter().position(|(_, p)| *p == project.placement);
    let hint = if let Placement::Worker(worker) = &project.placement
        && selected.is_none()
    {
        tr!("Pinned worker unavailable · {worker}", worker = worker.0)
    } else {
        String::new()
    };
    let options = choices
        .into_iter()
        .map(|(name, placement)| {
            (
                name,
                Intent::Fleet(Action::Place {
                    project: id,
                    placement,
                }),
            )
        })
        .collect();
    rows.push(
        row(tr!("Runs on"))
            .child(titled(tr!("Runs on"), hint))
            .child(segmented(
                tr!("Runs on"),
                options,
                selected.unwrap_or(usize::MAX),
                cx,
            ))
            .into_any_element(),
    );
    rows.extend(exclusions);
    rows
}

fn timestamp(ms: u64) -> String {
    orbist_trace::skip!(
        "timestamp only builds view elements from current state and changes nothing"
    );
    if ms == 0 {
        tr!("Unknown").to_owned()
    } else {
        super::cloud::time(ms / 1000)
    }
}

fn worker_row(w: &Worker, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!(
        "worker_row only builds view elements from current state and changes nothing"
    );
    let modes = [
        (tr!("Auto"), Participation::Automatic),
        (tr!("Explicit only"), Participation::ExplicitOnly),
        (tr!("Paused"), Participation::Paused),
    ];
    let selected = modes
        .iter()
        .position(|(_, m)| *m == w.mode)
        .unwrap_or_default();
    let options = modes
        .into_iter()
        .map(|(text, mode)| {
            (
                text.to_owned(),
                Intent::Fleet(Action::Participate {
                    worker: w.id.clone(),
                    mode,
                }),
            )
        })
        .collect();
    let mut details = vec![tr!(
        "Last contact · {contact} · Readings · {sample} · Free slots · {free}",
        contact = timestamp(w.last_contact_ms),
        sample = timestamp(w.observed_ms),
        free = w.free_slots
    )];
    details.extend(
        worker_exclusions(w, fleet_time())
            .into_iter()
            .map(|reason| rust_i18n::t!(reason).into_owned()),
    );
    let detail = details.join(" · ");
    row(format!("{} · {detail}", w.name))
        .child(titled(w.name.clone(), detail))
        .child(segmented(&w.name, options, selected, cx))
        .child(button(
            &w.name,
            tr!("Preview retirement"),
            Action::PreviewRetirement {
                worker: w.id.clone(),
            },
            cx,
        ))
        .into_any_element()
}

fn proposal_row(p: &Proposal, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!(
        "proposal_row only builds view elements from current state and changes nothing"
    );
    let (label, cancel) = match &p.action {
        Action::ReviewHost { id, .. } => (
            tr!("Approve"),
            Action::ReviewHost {
                id: id.clone(),
                allow: false,
            },
        ),
        Action::ConfirmMove { .. } => (tr!("Confirm move"), Action::Cancel { id: p.id.clone() }),
        Action::Retire { .. } => (
            tr!("Confirm retirement"),
            Action::Cancel { id: p.id.clone() },
        ),
        _ => {
            return row(p.title.clone())
                .child(titled(p.title.clone(), p.detail.clone()))
                .into_any_element();
        }
    };
    let mut line =
        row(format!("{} · {}", p.title, p.detail)).child(titled(p.title.clone(), p.detail.clone()));
    if !p.blocked {
        line = line.child(button(&p.title, label, p.action.clone(), cx));
    }
    if let Action::Retire { worker } = &p.action {
        line = line
            .child(button(
                &p.title,
                tr!("Abort retirement"),
                Action::AbortRetirement {
                    worker: worker.clone(),
                },
                cx,
            ))
            .child(button(
                &p.title,
                tr!("Emergency revoke"),
                Action::EmergencyRevoke {
                    worker: worker.clone(),
                    reason: tr!("Emergency revoke from Devices").to_string(),
                },
                cx,
            ));
    }
    line.child(button(&p.title, tr!("Cancel"), cancel, cx))
        .into_any_element()
}

fn evidence(a: &Attempt) -> String {
    orbist_trace::skip!(
        "evidence only builds view elements from current state and changes nothing"
    );
    let unknown = tr!("Unknown");
    let Some(s) = &a.started else {
        return tr!("Start details · {unknown}", unknown = unknown);
    };
    tr!(
        "{machine} · {driver} {version} · Model · {model} · Options · {options} · Account · {account} · Permissions · {permission} · Revision · {revision} · {workspace} · {time}",
        machine = s.machine,
        driver = s.driver,
        version = s.version.as_deref().unwrap_or(unknown),
        model = s.model.as_deref().unwrap_or(unknown),
        options = if s.options.is_empty() {
            unknown.to_owned()
        } else {
            s.options.join(", ")
        },
        account = s.masked_account,
        permission = s.permission,
        revision = s.revision,
        workspace = s.workspace,
        time = timestamp(s.at_ms)
    )
}

fn attempt_row(a: &Attempt, view: &View, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!(
        "attempt_row only builds view elements from current state and changes nothing"
    );
    let task = &a.id.task_id.0;
    let title = format!("{task} · {} · {}", a.id.attempt_id.0, a.state);
    let detail = tr!(
        "{origin} · {worker} · {reason} · {evidence} · Pending subtasks · {count}",
        origin = a.origin,
        worker = a.worker.0,
        reason = a.reason,
        evidence = evidence(a),
        count = a.pending_children
    );
    let mut line = row(format!("{title} · {detail}")).child(titled(title.clone(), detail));
    if a.active {
        line = line.child(button(
            &title,
            tr!("Stop this task"),
            Action::Stop {
                attempt: a.id.clone(),
            },
            cx,
        ));
        if a.pending_children > 0 {
            line = line.child(button(
                &title,
                tr!("Stop with subtasks"),
                Action::StopTree {
                    attempt: a.id.clone(),
                },
                cx,
            ));
        }
    }
    if a.movable
        && view
            .projects
            .iter()
            .any(|p| p.id == a.project && !p.local_only)
    {
        for w in &view.workers {
            if w.id != a.worker
                && w.projects.contains(&a.project)
                && worker_exclusions(w, fleet_time()).is_empty()
            {
                line = line.child(button(
                    &title,
                    &tr!("Preview move to {worker}", worker = w.name),
                    Action::PreviewMove {
                        attempt: a.id.clone(),
                        worker: w.id.clone(),
                    },
                    cx,
                ));
            }
        }
    }
    line.into_any_element()
}

pub(super) fn devices(view: &View, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    orbist_trace::skip!("devices only builds view elements from current state and changes nothing");
    let mut sections = vec![];
    if !view.proposals.is_empty() {
        sections.push(section(
            tr!("Pending approvals"),
            divided(view.proposals.iter().map(|p| proposal_row(p, cx))),
        ));
    }
    if !view.workers.is_empty() {
        sections.push(section(
            tr!("Workers"),
            divided(view.workers.iter().map(|w| worker_row(w, cx))),
        ));
    }
    if !view.attempts.is_empty() {
        sections.push(section(
            tr!("Task attempts"),
            divided(view.attempts.iter().map(|a| attempt_row(a, view, cx))),
        ));
    }
    sections
}
