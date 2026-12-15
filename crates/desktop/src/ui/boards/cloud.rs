use super::super::common::{keycap, mono, size_of};
use super::{
    Head, Shell, card, divided, field, label, link, outline, row, section, segmented, titled,
};
use crate::cloud::{Action, Sample, State, device_id};
use crate::pages::{Intent, SettingsTab};
use crate::theme;
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};
use orbist_protocol::cloud::{
    Capability, Category, CloudView, HealthView, Id, Issuer, PowerChange, ProviderKind, Reason,
    Resource, SessionView, SignInChoice, Usage,
};

fn provider(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Local => tr!("Local"),
        ProviderKind::OrbistManaged => tr!("Orbist Managed"),
        ProviderKind::Cloudflare => tr!("Cloudflare"),
        ProviderKind::Docker => tr!("Docker"),
    }
}
fn category(item: Category) -> &'static str {
    match item {
        Category::Preferences => tr!("Preferences"),
        Category::Tools => tr!("Tools"),
        Category::Instructions => tr!("Instructions"),
        Category::Skills => tr!("Skills"),
        Category::Mcp => "MCP",
        Category::AccountReferences => tr!("Account references"),
        Category::Projects => tr!("Projects"),
        Category::Policies => tr!("Policies"),
        Category::History => tr!("History"),
        Category::Checkpoints => tr!("Checkpoints"),
        Category::Usage => tr!("Usage"),
        Category::RawEdits => tr!("Uncommitted edits"),
    }
}
fn service(capability: Capability) -> &'static str {
    match capability {
        Capability::Discovery => tr!("Discovery"),
        Capability::Sync => tr!("Sync"),
        Capability::History => tr!("History"),
        Capability::Backup => tr!("Backup"),
        Capability::Relay => tr!("Relay"),
        Capability::Inbox => tr!("Inbox"),
        Capability::Witness => tr!("Witness"),
        Capability::Health => tr!("Health"),
        Capability::Push => tr!("Push notifications"),
    }
}
fn resource(kind: Resource) -> &'static str {
    match kind {
        Resource::Computers => tr!("Computers"),
        Resource::Phones => tr!("Phones"),
        Resource::Workspaces => tr!("Workspaces"),
        Resource::Storage => tr!("Storage in bytes"),
        Resource::Webhooks => tr!("Monthly webhooks"),
    }
}
fn reason(why: Reason) -> String {
    match why {
        Reason::Full(kind) => return tr!("{resource} at capacity", resource = resource(kind)),
        Reason::Offline => tr!("Offline"),
        Reason::MissingScope(_) | Reason::Denied => tr!("Permission required"),
        Reason::Locked => tr!("Locked"),
        Reason::Conflict => tr!("Conflicting changes"),
        Reason::Corrupt => tr!("Copy verification failed"),
        Reason::Stale => tr!("Outdated revision"),
        Reason::Paid => tr!("Paid service required"),
        Reason::FairUse => tr!("Relay limit reached"),
        Reason::Incompatible | Reason::Unsupported => tr!("Unsupported service"),
        Reason::Invalid => tr!("Invalid settings"),
        Reason::Unavailable => tr!("Service unavailable"),
    }
    .to_owned()
}
fn time(seconds: u64) -> String {
    if seconds < 86400 {
        return format!("{:02}:{:02}", seconds / 3600, seconds / 60 % 60);
    }
    i64::try_from(seconds)
        .ok()
        .and_then(|s| jiff::Timestamp::from_second(s).ok())
        .map_or_else(
            || tr!("Unknown").to_owned(),
            |ts| ts.strftime(tr!("%F %R UTC")).to_string(),
        )
}
fn confirmed(view: &CloudView) -> String {
    view.sync.last.map_or_else(
        || tr!("No confirmed copy").into(),
        |(rev, at)| format!("#{rev} · {}", time(at)),
    )
}
fn text(value: impl Into<String>) -> AnyElement {
    let value = value.into();
    row(value.clone())
        .text_size(size_of(13.0))
        .child(value)
        .into_any_element()
}
fn fact(name: &str, value: impl Into<String>) -> AnyElement {
    let value = value.into();
    row(format!("{name} · {value}"))
        .child(titled(name.to_owned(), ""))
        .child(mono(value, 12.0).text_color(theme::muted()))
        .into_any_element()
}
fn headline(name: &str, lede: &str) -> Head {
    let mut head = Head::new(name, lede);
    head.back = Some((tr!("Devices"), Intent::Open(SettingsTab::Devices)));
    head
}
pub fn summary(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let title = tr!("Personal cloud");
    let status = shell.sources().cloud().map_or_else(
        || tr!("Service unavailable").to_owned(),
        |view| {
            format!(
                "{} · {}",
                provider(view.routes.primary.kind),
                confirmed(&view)
            )
        },
    );
    card()
        .child(
            row(format!("{title} · {status}"))
                .child(titled(title, status))
                .child(link(
                    tr!("Open personal cloud"),
                    tr!("Open"),
                    Intent::Open(SettingsTab::PersonalCloud),
                    cx,
                )),
        )
        .into_any_element()
}

fn primary(name: &'static str, intent: Intent, cx: &mut Context<Shell>) -> AnyElement {
    let destructive = matches!(intent, Intent::Cloud(Action::Confirm));
    outline(name, name, intent, cx)
        .gap(px(8.0))
        .text_color(if destructive {
            theme::lava()
        } else {
            theme::accent()
        })
        .child(keycap("⏎"))
        .into_any_element()
}
fn action(name: &'static str, action: Action, cx: &mut Context<Shell>) -> AnyElement {
    outline(name, name, Intent::Cloud(action), cx).into_any_element()
}
fn review(state: &State, view: &CloudView) -> Option<Action> {
    if state.preview.is_some() {
        Some(Action::Confirm)
    } else if state.plan.is_some() {
        Some(Action::Enable)
    } else if state.selected.is_none()
        && !state.account
        && view.routes.primary.kind != ProviderKind::Local
        && view.sync.last.is_some()
    {
        Some(Action::Recover)
    } else {
        None
    }
}
pub fn main_action(shell: &Shell) -> Option<Intent> {
    let state = &shell.pages.cloud;
    match shell.pages.tab {
        SettingsTab::PersonalCloud => review(state, &shell.sources().cloud()?).map(Intent::Cloud),
        SettingsTab::DeviceHealth(index) => {
            let device = device_id(shell.sources(), index)?;
            let history = state
                .history
                .as_ref()
                .filter(|page| page.device == device)?;
            if history.sessions.is_empty() {
                return (device == Id::default()).then_some(Intent::Cloud(Action::Start(device)));
            }
            Some(Intent::Open(SettingsTab::MachineSetup(index)))
        }
        SettingsTab::MachineSetup(index) => {
            let session = state.history.as_ref()?.sessions.first()?;
            if session.ready || device_id(shell.sources(), index)? != session.request.device {
                return None;
            }
            let details = shell.sources().cloud_details();
            let login = crate::cloud::needs_login(
                session,
                details
                    .samples
                    .iter()
                    .find_map(|(id, s)| (*id == session.request.device).then_some(s)),
            );

            Some(Intent::Cloud(if login && !state.steps {
                Action::Steps
            } else {
                Action::Resume(session.id)
            }))
        }
        _ => None,
    }
}

fn capacity(view: &CloudView, kind: Resource) -> Option<&Usage> {
    view.effective
        .iter()
        .filter(|item| item.destination.kind == ProviderKind::OrbistManaged)
        .flat_map(|item| &item.limits)
        .find(|u| u.resource == kind)
}
pub fn full(shell: &Shell, kind: Resource) -> bool {
    shell.sources().cloud().is_some_and(|view| {
        view.routes.primary.kind == ProviderKind::OrbistManaged
            && capacity(&view, kind).is_some_and(|u| u.used >= u.limit)
    })
}
fn columns(items: impl IntoIterator<Item = AnyElement>, width: f32) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .children(
            items
                .into_iter()
                .map(|item| div().flex_1().min_w(px(width)).child(item)),
        )
        .into_any_element()
}
fn limits(shell: &Shell, view: &CloudView, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let mut rows = vec![];
    let mut members = vec![];
    let details = shell.sources().cloud_details();
    for kind in Resource::ALL {
        let Some(usage) = capacity(view, kind) else {
            continue;
        };
        let title = resource(kind);
        let list = details.lists.iter().find(|(res, _)| *res == kind);
        let count = format!("{} / {}", usage.used, usage.limit);
        let note = if usage.used >= usage.limit {
            reason(Reason::Full(kind))
        } else if kind == Resource::Workspaces {
            tr!("Each workspace can hold many projects.").into()
        } else {
            usage.reset.clone().unwrap_or_default()
        };
        rows.push(
            row(format!("{title} · {count}"))
                .child(titled(title, note))
                .children(list.is_none().then(|| mono(count.clone(), 12.0)))
                .children(list.map(|_| {
                    link(
                        tr!("Show {resource}", resource = title.to_lowercase()),
                        count,
                        Intent::Cloud(Action::List(kind)),
                        cx,
                    )
                }))
                .into_any_element(),
        );
        if shell.pages.cloud.list == Some(kind)
            && let Some((_, names)) = list
        {
            members.extend(names.iter().map(text));
        }
    }
    (!rows.is_empty()).then(|| {
        section(
            tr!("Orbist Managed · account limits"),
            divided(std::iter::once(columns(rows, 235.0)).chain(members)),
        )
    })
}
fn account(view: &CloudView, state: &State, cx: &mut Context<Shell>) -> AnyElement {
    let title = tr!("Orbist account");
    let note = match view.identity.issuer {
        Some(Issuer::GitHub) => "GitHub",
        Some(Issuer::Google) => "Google",
        None => tr!("Optional for Local and self-hosting. Sign-in grants no device access."),
    };
    let mut line = row(format!("{title} · {note}")).child(titled(title, note));
    if state.account {
        line = line
            .child(action(
                tr!("Continue with GitHub"),
                Action::SignIn(SignInChoice::GitHub),
                cx,
            ))
            .child(action(
                tr!("Continue with Google"),
                Action::SignIn(SignInChoice::Google),
                cx,
            ));
    } else if view.identity.issuer.is_none() {
        line = line.child(action(tr!("Sign in"), Action::Account, cx));
    }
    line.into_any_element()
}
fn storage(shell: &Shell, view: &CloudView, cx: &mut Context<Shell>) -> AnyElement {
    let state = &shell.pages.cloud;
    let saved = view.routes.primary.kind;
    let kind = state.selected.unwrap_or(saved);
    let choices = ProviderKind::ALL.map(|p| (provider(p).into(), Intent::Cloud(Action::Select(p))));
    let selected = ProviderKind::ALL
        .iter()
        .position(|p| *p == kind)
        .unwrap_or_default();
    let title = tr!("Primary");
    let mut rows = vec![
        row(format!("{title} · {}", provider(saved)))
            .child(titled(title, provider(saved)))
            .child(segmented(title, choices.into(), selected, cx))
            .into_any_element(),
    ];
    if kind == ProviderKind::Local {
        rows.push(text(tr!(
            "Work stays on paired computers. No cloud recovery."
        )));
    } else if state.selected.is_some() && state.plan.is_none() && !state.account {
        if ProviderKind::SELF_HOSTED.contains(&kind) {
            let hint = if kind == ProviderKind::Docker {
                tr!("Docker volume")
            } else {
                tr!("Cloudflare account")
            };
            rows.push(
                row(tr!("Destination ID"))
                    .child(titled(hint, tr!("Use the configured destination ID.")))
                    .child(field(hint, &shell.forms.destination).w(px(160.0)))
                    .child(action(
                        tr!("Review destination"),
                        Action::Review(String::new()),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
    } else if !state.account {
        let destination = state
            .plan
            .as_ref()
            .map_or(view.routes.primary, |p| p.value.routes.primary);
        let details = shell.sources().cloud_details();
        let name = details
            .destinations
            .into_iter()
            .find(|(k, _)| *k == kind)
            .map_or_else(
                || format!("{} · #{}", provider(kind), number(destination.instance)),
                |(_, name)| name,
            );
        if view.identity.issuer.is_some() && !state.account {
            rows.push(columns(
                [fact(tr!("Destination"), name), account(view, state, cx)],
                320.0,
            ));
        } else {
            rows.push(fact(tr!("Destination"), name));
        }
        let categories = state
            .plan
            .as_ref()
            .map_or(&view.sync.categories, |p| &p.value.categories)
            .iter()
            .copied()
            .map(category)
            .collect::<Vec<_>>()
            .join(", ");
        let title = tr!("Encrypted sync");
        rows.push(
            row(format!("{title} · {categories}"))
                .child(titled(title, categories))
                .into_any_element(),
        );
    }
    if view.identity.issuer.is_none() || state.account || kind == ProviderKind::Local {
        rows.push(account(view, state, cx));
    }
    rows.extend(route_actions(state, view, kind, cx));
    section(tr!("Storage"), divided(rows))
}
fn route_actions(
    state: &State,
    view: &CloudView,
    kind: ProviderKind,
    cx: &mut Context<Shell>,
) -> Vec<AnyElement> {
    let saved = view.routes.primary.kind;
    let mut rows = vec![];
    if let Some(plan) = &state.plan {
        for change in &plan.value.changed {
            if let Err(error) = change.status {
                rows.push(fact(service(change.capability), reason(error)));
            }
        }
        let name = if kind == saved {
            tr!("Reset override")
        } else if kind == ProviderKind::Local {
            tr!("Use Local")
        } else {
            tr!("Enable encrypted sync")
        };
        rows.push(
            row(name)
                .child(primary(name, Intent::Cloud(Action::Enable), cx))
                .child(action(tr!("Cancel"), Action::Cancel, cx))
                .into_any_element(),
        );
    } else if state.selected.is_some() || state.account {
        rows.push(
            row(tr!("Cancel changes"))
                .child(action(tr!("Cancel"), Action::Cancel, cx))
                .into_any_element(),
        );
    } else {
        let title = tr!("Advanced overrides");
        let note = if view.routes.overrides.is_empty() {
            tr!("All settings follow the primary.")
        } else {
            tr!("Exceptions apply to new data only.")
        };
        rows.push(
            row(title)
                .child(titled(title, note))
                .child(action(
                    if state.advanced {
                        tr!("Hide")
                    } else {
                        tr!("Edit")
                    },
                    Action::Advanced,
                    cx,
                ))
                .into_any_element(),
        );
        if state.advanced {
            for capability in Capability::ALL {
                let route = view.routes.overrides.get(&capability);
                let name = service(capability);
                let value = provider(route.unwrap_or(&view.routes.primary).kind);
                rows.push(
                    row(format!("{name} · {value}"))
                        .child(titled(name, value))
                        .children(route.map(|_| {
                            outline(
                                tr!("Reset {service}", service = name),
                                tr!("Reset"),
                                Intent::Cloud(Action::Reset(capability)),
                                cx,
                            )
                        }))
                        .into_any_element(),
                );
            }
        }
    }
    rows
}
fn number(id: Id) -> String {
    serde_json::to_string(&id).unwrap_or_default()
}
fn recovery(shell: &Shell, view: &CloudView, cx: &mut Context<Shell>) -> AnyElement {
    let title = tr!("Last confirmed copy");
    let value = confirmed(view);
    let mut rows = vec![
        row(format!("{title} · {value}"))
            .child(titled(title, value))
            .children(
                (shell.pages.cloud.preview.is_none() && view.sync.last.is_some())
                    .then(|| primary(tr!("Review recovery"), Intent::Cloud(Action::Recover), cx)),
            )
            .into_any_element(),
    ];
    if let Some(stalled) = view.sync.stalled {
        let title = tr!("Sync paused");
        let why = reason(stalled);
        rows.push(
            row(format!("{title} · {why}"))
                .child(titled(
                    title,
                    tr!(
                        "{reason} · {count} pending",
                        reason = why,
                        count = view.sync.pending
                    ),
                ))
                .child(action(tr!("Retry sync"), Action::Retry, cx))
                .into_any_element(),
        );
    }
    if let Some(change) = &shell.pages.cloud.preview {
        let preview = &change.value;
        let workspace = shell
            .sources()
            .cloud_details()
            .workspace
            .unwrap_or_else(|| tr!("Workspace #{id}", id = number(preview.workspace)));
        rows.push(text(format!(
            "{workspace} · #{} · {}",
            preview.revision,
            time(preview.confirmed_at)
        )));
        let target = shell
            .sources()
            .cloud_details()
            .devices
            .into_iter()
            .find(|(_, id)| *id == preview.destination)
            .map_or_else(
                || format!("#{}", number(preview.destination)),
                |(name, _)| name,
            );
        rows.push(fact(tr!("Restore to"), target));
        if preview.local_bytes_at_risk > 0 {
            rows.push(text(tr!("Unsynced changes will be lost.")));
            rows.push(fact(
                tr!("Bytes at risk"),
                preview.local_bytes_at_risk.to_string(),
            ));
        }
        rows.push(
            row(tr!("Confirm recovery"))
                .child(primary(
                    tr!("Replace local data"),
                    Intent::Cloud(Action::Confirm),
                    cx,
                ))
                .child(action(tr!("Cancel"), Action::Cancel, cx))
                .into_any_element(),
        );
    }
    if shell.pages.cloud.preview.is_none() {
        return section(tr!("Recovery"), card().child(columns(rows, 340.0)));
    }
    section(tr!("Recovery"), divided(rows))
}
pub fn page(shell: &Shell, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    let head = headline(
        tr!("Personal cloud"),
        tr!("Choose where to sync and recover your work. New workspaces start on Local."),
    );
    let Some(view) = shell.sources().cloud() else {
        return (head, vec![text(tr!("Service unavailable"))]);
    };
    let state = &shell.pages.cloud;
    let mut body = vec![];
    if let Some(message) = state.message {
        body.push(text(message));
    }
    if state.preview.is_none() {
        body.push(storage(shell, &view, cx));
    }
    if state.selected.is_none() && !state.account && state.plan.is_none() {
        if state.preview.is_none() {
            body.extend(limits(shell, &view, cx));
        }
        if view.routes.primary.kind != ProviderKind::Local {
            body.push(recovery(shell, &view, cx));
        }
    }
    (head, body)
}

pub fn health(shell: &Shell, index: usize, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    let sources = shell.sources();
    let board = sources.devices();
    let Some(device) = board.devices.get(index).filter(|d| !d.phone) else {
        return (
            headline(tr!("Devices"), ""),
            vec![text(tr!("Service unavailable"))],
        );
    };
    let name = &device.name;
    let head = headline(name, &device.status);
    let Some(id) = device_id(sources, index) else {
        return (head, vec![text(tr!("No health readings available"))]);
    };
    let details = sources.cloud_details();
    let sample = details
        .samples
        .iter()
        .find_map(|(key, s)| (*key == id).then_some(s));
    let history = shell
        .pages
        .cloud
        .history
        .as_ref()
        .filter(|h| h.device == id);
    let session = history
        .and_then(|h| h.sessions.first())
        .filter(|s| s.request.device == id);
    if matches!(shell.pages.tab, SettingsTab::MachineSetup(_))
        && let Some(session) = session
    {
        return setup(shell, index, name, session, sample, cx);
    }
    let mut body = vec![];
    let mut power = None;
    let mut rows = vec![];
    rows.extend(shell.pages.cloud.message.map(text));
    if let Some(reading) = sources
        .cloud()
        .and_then(|view| view.health.into_iter().find(|h| h.device == id))
    {
        if reading.policy.device == id {
            power = Some(reading.policy.clone());
        }
        rows.extend(metrics(&reading, sample));
    }
    if rows.is_empty() {
        rows.push(text(tr!("No health readings available")));
    }
    body.push(section(tr!("Health"), card().child(columns(rows, 340.0))));
    if let Some(policy) = power {
        body.push(power_controls(&policy, cx));
    }
    let mut rows = vec![];
    if let Some(history) = history {
        rows.extend(
            history
                .entries
                .iter()
                .map(|entry| text(crate::cloud::event(entry))),
        );
    }
    if let Some(session) = session {
        let title = if session.ready {
            tr!("Setup complete")
        } else {
            tr!("Machine setup")
        };
        rows.push(
            row(title)
                .child(titled(title, tr!("Environment agent")))
                .child(primary(
                    tr!("Open session"),
                    Intent::Open(SettingsTab::MachineSetup(index)),
                    cx,
                ))
                .into_any_element(),
        );
    }
    if session.is_none() && history.is_some() && id == Id::default() {
        rows.push(
            row(tr!("Machine setup"))
                .child(titled(
                    tr!("Machine setup"),
                    tr!("Default template · Restricted access"),
                ))
                .child(primary(
                    tr!("Start setup"),
                    Intent::Cloud(Action::Start(id)),
                    cx,
                ))
                .into_any_element(),
        );
    }
    if !rows.is_empty() {
        body.push(section(tr!("History"), divided(rows)));
    }
    (head, body)
}

fn metrics(reading: &HealthView, sample: Option<&Sample>) -> Vec<AnyElement> {
    let mut rows = vec![];
    if reading.stale {
        rows.push(text(tr!("Readings stale")));
    }
    if let Some(at) = reading.last_contact {
        rows.push(fact(tr!("Last contact"), time(at)));
    }
    if let Some(s) = sample {
        rows.push(fact(tr!("Connection"), s.connection));
        rows.push(fact(tr!("Configuration"), tr!("rev {n}", n = s.revision)));
    }
    if !reading.power.is_empty() {
        rows.push(fact(tr!("Power"), crate::cloud::event(&reading.power)));
    }
    if let Some(free) = reading.free_memory {
        let gb = free >> 10;
        let display = sample.map_or_else(
            || tr!("{free} MiB free", free = free),
            |s| {
                tr!(
                    "{used} / {total} GB",
                    used = s.memory_gb.saturating_sub(gb),
                    total = s.memory_gb
                )
            },
        );
        rows.push(fact(tr!("Memory"), display));
    }
    if let Some(s) = sample {
        rows.push(fact(
            tr!("Agents"),
            format!("{} / {}", s.agents, reading.agent_slots),
        ));
        rows.push(fact(
            tr!("Builds"),
            format!("{} / {}", s.builds, reading.build_slots),
        ));
    } else if reading.last_contact.is_some() {
        rows.push(fact(tr!("Agent slots"), reading.agent_slots.to_string()));
        rows.push(fact(tr!("Build slots"), reading.build_slots.to_string()));
    }
    if !reading.recommendation.is_empty() {
        rows.push(fact(
            tr!("Recommendation"),
            crate::cloud::event(&reading.recommendation),
        ));
    }

    rows
}
fn power_controls(policy: &PowerChange, cx: &mut Context<Shell>) -> AnyElement {
    let controls = [
        (
            tr!("Smart wake"),
            tr!("Wake for eligible work."),
            policy.wake,
        ),
        (
            tr!("Smart sleep"),
            tr!("Sleep only when idle and safe to disconnect."),
            policy.sleep,
        ),
    ];
    let toggles = controls
        .into_iter()
        .enumerate()
        .map(|(index, (name, note, on))| {
            let mut next = policy.clone();
            if index == 0 {
                next.wake = !on;
            } else {
                next.sleep = !on;
            }
            if next.start_hour == next.end_hour {
                next.start_hour = 0;
                next.end_hour = 24;
            }
            row(name)
                .child(titled(name, note))
                .child(super::switch(
                    name,
                    on,
                    Intent::Cloud(Action::Power(next)),
                    cx,
                ))
                .into_any_element()
        });

    section(
        tr!("Power · off by default"),
        card().child(columns(toggles, 340.0)),
    )
}
fn setup(
    shell: &Shell,
    index: usize,
    name: &str,
    session: &SessionView,
    sample: Option<&Sample>,
    cx: &mut Context<Shell>,
) -> (Head, Vec<AnyElement>) {
    let title = tr!("Machine setup · {name}", name = name);
    let mut head = headline(&title, tr!("First Mate → Environment agent"));
    head.back = Some((
        tr!("Health and history"),
        Intent::Open(SettingsTab::DeviceHealth(index)),
    ));
    let mut rows = vec![
        row(title.clone())
            .child(titled(title, format!("ENV-{}", number(session.id))))
            .into_any_element(),
    ];
    if sample.is_some() {
        let steps = [
            tr!("Pair"),
            tr!("Apply template"),
            tr!("Install tools"),
            tr!("Sign in"),
            tr!("Verify"),
        ];
        let done = if session.ready {
            steps.len()
        } else {
            session.steps.len()
        };
        let track =
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .children(steps.into_iter().enumerate().map(|(i, step)| {
                    let color = if i == done {
                        theme::accent()
                    } else {
                        theme::muted()
                    };
                    let status = if i < done {
                        format!("✓ {step}")
                    } else {
                        step.into()
                    };
                    label(status.clone())
                        .flex_1()
                        .min_w(px(72.0))
                        .border_t_2()
                        .border_color(color)
                        .pt(px(6.0))
                        .text_size(size_of(12.0))
                        .text_color(color)
                        .child(status)
                }));
        rows.push(div().p(px(16.0)).child(track).into_any_element());
    } else {
        rows.extend(
            session
                .steps
                .iter()
                .map(|value| text(crate::cloud::event(value))),
        );
    }
    let login = crate::cloud::needs_login(session, sample);
    if session.ready {
        rows.push(text(tr!("Setup complete")));
    } else if login && !shell.pages.cloud.steps {
        rows.push(text(tr!(
            "Sign in on {name} to run assigned tasks. Verification follows automatically.",
            name = name
        )));
        rows.push(primary(
            tr!("Show sign-in steps"),
            Intent::Cloud(Action::Steps),
            cx,
        ));
    } else {
        if login && sample.is_none() {
            rows.push(text(tr!(
                "Sign in to the local account on {name}. Credentials stay there.",
                name = name
            )));
        } else if login {
            rows.push(text(tr!(
                "Sign in to Codex on {name}. Credentials stay there.",
                name = name
            )));
        }
        rows.push(primary(
            tr!("Resume setup"),
            Intent::Cloud(Action::Resume(session.id)),
            cx,
        ));
    }
    rows.extend(shell.pages.cloud.message.map(text));
    (head, vec![divided(rows).into_any_element()])
}
