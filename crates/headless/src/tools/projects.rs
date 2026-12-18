use super::text;
use crate::view::{self, PRINCIPAL};
use orbist_domain::{projects::NavigationTarget, tasks::TaskId};
use orbist_engine::{
    desktop::{self, Destination},
    execution::{self, System1Receipt},
    work,
};
use orbist_fleet::Coordinator;
use orbist_protocol::{CardKind, CardView, CrewStatus, MateView};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Create,
    Home,
    Board,
    Settings,
    Progress,
    Usage,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    action: Action,
    name: Option<String>,
    folder: Option<PathBuf>,
    repo: Option<String>,
}

fn go(
    home: &mut Coordinator,
    target: NavigationTarget,
    destination: Destination,
    name: Option<String>,
) -> Result<Value, String> {
    orbist_trace::skip!("Desktop records the typed navigation without folder details");
    if destination != Destination::Folder {
        work::select(home, PRINCIPAL, target).map_err(|e| format!("{e:?}"))?;
    }
    let nonce = getrandom::u64().map_err(|e| e.to_string())?;
    desktop::navigate(
        home,
        &desktop::Navigation {
            nonce,
            target,
            destination,
            name,
        },
    )
    .map_err(text)?;
    if destination == Destination::Folder {
        return Ok(json!({"question":"Which folder should I use? Choose a folder in the picker."}));
    }
    Ok(json!({"mate":target.conversation().0,"destination":destination}))
}

fn clone_repo(repo: &str, folder: Option<PathBuf>) -> Result<PathBuf, String> {
    orbist_trace::skip!("Repository URLs and destination paths are private");
    let path = repo
        .strip_prefix("https://")
        .filter(|s| {
            s.contains('/')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
        })
        .ok_or("Use an HTTPS repository URL without credentials")?;
    let leaf = path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim_end_matches(".git");
    if leaf.is_empty() || leaf == "." || leaf == ".." {
        return Err("Missing repository name".into());
    }
    let dest = match folder {
        Some(path) => path,
        None => std::env::home_dir()
            .ok_or("Missing home folder")?
            .join(leaf),
    };
    if !dest.is_absolute() || dest.exists() {
        return Err("Choose a new absolute destination".into());
    }
    let status = std::process::Command::new("git")
        .args(["clone", "--quiet", "--", repo])
        .arg(&dest)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "https")
        .output()
        .map_err(text)?
        .status;
    if !status.success() {
        return Err("Could not clone repository".into());
    }
    Ok(dest)
}

fn create(
    home: &mut Coordinator,
    name: Option<&str>,
    folder: Option<PathBuf>,
    repo: Option<String>,
) -> Result<Value, String> {
    orbist_trace::skip!("add_project and the navigation commit record project creation");
    let path = match repo {
        Some(url) => Some(clone_repo(&url, folder)?),
        None => folder,
    };
    let Some(path) = path.filter(|p| p.is_absolute() && p.is_dir()) else {
        return go(
            home,
            NavigationTarget::Global,
            Destination::Folder,
            name.map(String::from),
        );
    };
    let id = crate::settings::add_project(
        home,
        path.to_str().ok_or("Invalid path")?,
        name.unwrap_or_default(),
        name,
    )?;
    if !work::project_enabled(home, id).map_err(text)? {
        return Err("Project unavailable".into());
    }
    go(home, NavigationTarget::Project(id), Destination::Home, None)
}

pub(super) fn handle(
    home: &mut Coordinator,
    agent: &str,
    request: Request,
) -> Result<Value, String> {
    orbist_trace::skip!("Navigation and summary commits record the action");
    if desktop::task_of(home, agent)
        .map_err(text)?
        .is_none_or(|task| task.target != NavigationTarget::Global)
    {
        return Err("Only Global can manage projects".into());
    }
    let Request {
        action,
        name,
        folder,
        repo,
    } = request;
    let name = name.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if name.is_some_and(|s| s.len() > 256 || s.chars().any(char::is_control)) {
        return Err("Invalid project name".into());
    }
    if matches!(action, Action::Create) {
        return create(home, name, folder, repo);
    }
    let view = view::read(home).map_err(text)?;
    let summary = matches!(action, Action::Progress | Action::Usage);
    let mut selected = Vec::new();
    for mate in &view.mates {
        if let NavigationTarget::Project(id) = mate.target {
            if !work::project_enabled(home, id).map_err(text)? {
                continue;
            }
        } else if summary {
            continue;
        }
        if name.map_or(summary || mate.target == view.selected, |s| {
            mate.id == s || mate.name.eq_ignore_ascii_case(s)
        }) {
            selected.push(mate);
        }
    }
    if selected.is_empty() || (selected.len() > 1 && name.is_some()) {
        return Err("Choose an available project by unique name or project/id".into());
    }
    let destination = match action {
        Action::Home => Destination::Home,
        Action::Board => Destination::Board,
        Action::Settings => Destination::Settings,
        Action::Progress | Action::Usage => {
            let mut lines = Vec::new();
            for mate in selected {
                let result = if matches!(action, Action::Progress) {
                    progress(home, mate)?
                } else {
                    usage(home, mate)?
                };
                lines.push(format!("{} · {result}", mate.name));
            }
            let lead = desktop::scrubbed(&lines.join("\n"));
            let id = format!(
                "summary/{agent}/{}",
                if matches!(action, Action::Progress) {
                    "progress"
                } else {
                    "usage"
                }
            );
            desktop::publish_summary(
                home,
                &CardView {
                    id: id.clone(),
                    task: agent.into(),
                    kind: CardKind::Evidence,
                    lead: lead.clone(),
                    update: format!("{id}/{}", view::millis()),
                    risk: None,
                    command: None,
                },
            )
            .map_err(text)?;
            return Ok(json!({"card":id,"summary":lead}));
        }
        Action::Create => return Err("Missing folder".into()),
    };
    go(home, selected[0].target, destination, None)
}

fn progress(home: &Coordinator, mate: &MateView) -> Result<String, String> {
    orbist_trace::skip!("Read only the selected project's task evidence");
    let mut done = 0;
    let mut blocked = 0;
    let mut decisions = Vec::new();
    let mut prs = Vec::<String>::new();
    for crew in mate.crew.iter().rev() {
        match crew.status {
            CrewStatus::Landed => done += 1,
            CrewStatus::Asking => {
                blocked += 1;
                decisions.push(format!("{} — {}", crew.title, crew.note));
            }
            CrewStatus::Failed | CrewStatus::Blocked => blocked += 1,
            CrewStatus::Queued | CrewStatus::Working => {}
        }
        let mut evidence = work::evidence(home, &TaskId(crew.task.clone())).map_err(text)?;
        evidence.extend(
            desktop::turns(home, &crew.task)
                .map_err(text)?
                .into_iter()
                .rev()
                .map(|turn| turn.message),
        );
        for word in evidence
            .iter()
            .map(String::as_str)
            .chain([crew.note.as_str()])
            .flat_map(str::split_whitespace)
        {
            if (word.contains("/pull/") || word.contains("/merge_requests/"))
                && prs.len() < 5
                && !prs.iter().any(|s| s == word)
            {
                prs.push(word.to_owned());
            }
        }
    }
    let list = |items: Vec<String>| {
        if items.is_empty() {
            "none".into()
        } else {
            items.join(", ")
        }
    };
    Ok(format!(
        "{done} done · {} in progress · {blocked} blocked\nRecent PRs — {}\nPending decisions — {}",
        mate.crew.len() - done - blocked,
        list(prs),
        list(decisions)
    ))
}

#[derive(Default)]
struct Total {
    attempts: u64,
    system_tokens: Option<u64>,
    runs: usize,
    seconds: u64,
    tokens: Option<u64>,
}

type UsageByAccount = BTreeMap<(String, String), Total>;

fn system1_usage(home: &mut Coordinator, mate: &MateView) -> Result<UsageByAccount, String> {
    orbist_trace::skip!(
        "Group project receipts by machine and account without logging identifiers"
    );
    let mut totals = UsageByAccount::new();
    let project = mate
        .id
        .strip_prefix("project/")
        .ok_or("Missing project ID")?;
    for (operation, receipt) in
        execution::system1_receipts(&desktop::Journal(home)).map_err(text)?
    {
        if operation.project == project
            && let System1Receipt::Attempt { spend, .. } = receipt
        {
            let total = totals
                .entry((operation.machine, operation.account))
                .or_default();
            total.attempts += 1;
            total.system_tokens = match (total.system_tokens, spend.input, spend.output) {
                (previous, Some(input), Some(output))
                    if previous.is_some() || total.attempts == 1 =>
                {
                    previous
                        .unwrap_or_default()
                        .checked_add(input)
                        .and_then(|n| n.checked_add(output))
                }
                _ => None,
            };
        }
    }
    Ok(totals)
}

fn usage(home: &mut Coordinator, mate: &MateView) -> Result<String, String> {
    orbist_trace::skip!("Aggregate existing per-task charges without recording account names");
    let mut totals = system1_usage(home, mate)?;
    let runs = desktop::runs(home).map_err(text)?;
    let spends = desktop::spends(home).map_err(text)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    for crew in &mate.crew {
        let run = runs.iter().find(|r| r.task == crew.task && r.started > 0);
        let device = home
            .assignments()
            .filter(|(a, _)| a.task_id.0 == crew.task)
            .last()
            .map_or_else(
                || home.identity().node_key.0.clone(),
                |(_, a)| a.node.0.clone(),
            );
        let mut charges: Vec<_> = spends
            .iter()
            .filter(|s| s.charge == crew.task)
            .map(|s| (s.account.clone(), Some(s.cost)))
            .collect();
        if charges.is_empty() {
            let turns = desktop::turns(home, &crew.task).map_err(text)?;
            if turns.is_empty() && run.is_none() {
                continue;
            }
            charges.push((
                run.map_or_else(String::new, |r| r.account.clone()),
                (!turns.is_empty()).then(|| turns.iter().map(|t| t.tokens).sum()),
            ));
        }
        if let Some(run) = run
            && !run.account.is_empty()
            && !charges.iter().any(|(account, _)| *account == run.account)
        {
            charges.push((run.account.clone(), None));
        }
        for (index, (account, tokens)) in charges.into_iter().enumerate() {
            let assigned =
                run.filter(|r| r.account == account || (index == 0 && r.account.is_empty()));
            let label = if account.is_empty() {
                "unknown".to_owned()
            } else {
                account
            };
            let total = totals.entry((device.clone(), label)).or_default();
            if let Some(tokens) = tokens {
                total.tokens = Some(total.tokens.unwrap_or_default().saturating_add(tokens));
            }
            if let Some(run) = assigned {
                total.runs += 1;
                total.seconds +=
                    if run.ended == 0 { now } else { run.ended }.saturating_sub(run.started);
            }
        }
    }
    if totals.is_empty() {
        return Ok("No recorded usage".into());
    }
    Ok(totals
        .into_iter()
        .map(|((device, account), t)| {
            format!(
                "Device {device} · Account {account} · {} tokens · {} runs · {} s{}",
                t.tokens.map_or_else(|| "unknown".into(), |n| n.to_string()),
                t.runs,
                t.seconds,
                if t.attempts == 0 {
                    String::new()
                } else {
                    format!(
                        " · System 1 {} attempts · {} tokens",
                        t.attempts,
                        t.system_tokens
                            .map_or_else(|| "unknown".into(), |n| n.to_string())
                    )
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n"))
}
