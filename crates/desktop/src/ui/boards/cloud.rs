use super::super::common::{
    control, disabled_sign_in, icon, keycap, mono, setup_steps, sign_in_note, size_of,
};
use super::{
    Head, Shell, act, card, divided, field, label, link, outline, row, section, segmented, switch,
    titled,
};
use crate::cloud::{Action, Sample, State, device_id};
use crate::model::Provider;
use crate::pages::{Intent, SettingsTab};
use crate::sources::{Device, DeviceAction};
use crate::theme;
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Role, SharedString, Styled, div,
    px, svg,
};
use orbist_engine::personal_cloud::DEFAULT_CATEGORIES;
use orbist_protocol::cloud::{
    ApprovedPrune, Capability, Category, CloudView, HealthView, HistoryPage, Id, Issuer,
    NetworkMode, Phase, Profile, ProviderKind, ProviderSetup, Reason, Resource, ScanMode,
    SessionView, Side, SignInChoice, UpgradeChoice, Usage,
};

fn network_label(mode: NetworkMode) -> &'static str {
    orbist_trace::skip!("Pure display text mapping for NetworkMode");
    match mode {
        NetworkMode::Online => tr!("Online"),
        NetworkMode::Privacy => tr!("Privacy"),
        NetworkMode::Offline => tr!("Offline"),
    }
}
fn network_note(mode: NetworkMode) -> &'static str {
    orbist_trace::skip!("Pure display text mapping for NetworkMode explanation");
    match mode {
        NetworkMode::Online => tr!("All network features and Orbist services are enabled."),
        NetworkMode::Privacy => {
            tr!(
                "Direct sync and authorized providers stay active. Orbist services and diagnostics are blocked."
            )
        }
        NetworkMode::Offline => {
            tr!(
                "Strict offline mode. Zero outbound traffic, including discovery, providers, push, and diagnostics."
            )
        }
    }
}
fn network(view: &CloudView, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Render only; SetNetwork actions trace transitions");
    let modes = [
        NetworkMode::Online,
        NetworkMode::Privacy,
        NetworkMode::Offline,
    ];
    let choices = modes.map(|m| {
        (
            network_label(m).into(),
            Intent::Cloud(Action::SetNetwork(m)),
        )
    });
    let picked = modes
        .iter()
        .position(|m| *m == view.network)
        .unwrap_or_default();
    let title = tr!("Network mode");
    let rows = vec![
        row(format!("{title} · {}", network_label(view.network)))
            .child(titled(title, network_label(view.network)))
            .child(segmented(title, choices.into(), picked, cx))
            .into_any_element(),
        text(network_note(view.network)),
    ];
    section(title, divided(rows))
}
fn policy(view: &CloudView, state: &State, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Render only; policy actions trace transitions");
    let blocked = view.sync.stalled == Some(Reason::Conflict)
        || state
            .conflicts
            .as_ref()
            .is_some_and(|c| !c.conflicts.is_empty());
    let mut rows = Vec::new();
    if blocked {
        rows.push(
            row(tr!("Sync policy locked"))
                .child(titled(
                    tr!("Sync policy locked"),
                    tr!("Resolve sync conflicts before changing sync settings."),
                ))
                .into_any_element(),
        );
    }
    let retention_label = tr!("Retention");
    let retention_sub = tr!(
        "Keep last {count} verified copies",
        count = view.sync.policy.retention
    );
    let mut retention_row = row(format!("{retention_label} · {retention_sub}"))
        .child(titled(retention_label, retention_sub));
    if !blocked {
        for (copies, button) in [
            (1, tr!("Keep 1")),
            (5, tr!("Keep 5")),
            (10, tr!("Keep 10")),
            (25, tr!("Keep 25")),
        ] {
            let active = view.sync.policy.retention == copies;
            let mut pill = outline(
                format!("{retention_label}: {button}"),
                button,
                Intent::Cloud(Action::SetRetention(copies)),
                cx,
            );
            if active {
                pill = pill.border_color(theme::accent()).bg(theme::accent_fill());
            }
            retention_row = retention_row.child(pill);
        }
        retention_row = retention_row.child(action(tr!("Sync now"), Action::Retry, cx));
    }
    rows.push(retention_row.into_any_element());
    policy_category_rows(view, blocked, &mut rows, cx);
    policy_secret_rows(view, blocked, &mut rows, cx);
    section(tr!("Sync policy"), divided(rows))
}

fn policy_category_rows(
    view: &CloudView,
    blocked: bool,
    rows: &mut Vec<AnyElement>,
    cx: &mut Context<Shell>,
) {
    orbist_trace::skip!("Render only; category toggle actions trace transitions");
    for item in DEFAULT_CATEGORIES
        .into_iter()
        .chain(std::iter::once(Category::RawEdits))
    {
        let enabled = if item == Category::RawEdits {
            view.sync.policy.edits.is_some()
        } else {
            !view.sync.policy.excluded.contains(&item)
        };
        let name = category(item);
        let note = if item == Category::RawEdits {
            tr!("Opt-in backup of uncommitted working edits.")
        } else {
            ""
        };
        let mut line = row(format!(
            "{name} · {}",
            if enabled { tr!("on") } else { tr!("off") }
        ))
        .child(titled(name, note));
        if blocked {
            line = line.child(text(if enabled {
                tr!("Included")
            } else {
                tr!("Excluded")
            }));
        } else {
            line = line.child(switch(
                name,
                enabled,
                Intent::Cloud(Action::ToggleCategory(item)),
                cx,
            ));
        }
        rows.push(line.into_any_element());
    }
}

fn policy_secret_rows(
    view: &CloudView,
    blocked: bool,
    rows: &mut Vec<AnyElement>,
    cx: &mut Context<Shell>,
) {
    orbist_trace::skip!("Render only; secret recipient actions trace transitions");
    if view.secret_recipients.is_empty() {
        return;
    }
    let current = view.sync.policy.secrets;
    let current_name = current
        .and_then(|id| {
            view.secret_recipients
                .iter()
                .find(|(member_id, _)| *member_id == id)
                .map(|(_, name)| name.clone())
        })
        .unwrap_or_else(|| tr!("Excluded").to_owned());
    let secrets_title = tr!("Encrypted secrets");
    let mut secret_row =
        row(format!("{secrets_title} · {current_name}")).child(titled(secrets_title, current_name));
    if !blocked {
        secret_row = secret_row.child(outline(
            tr!("Exclude secrets"),
            tr!("Exclude"),
            Intent::Cloud(Action::ToggleSecret(None)),
            cx,
        ));
        for (member_id, member_name) in &view.secret_recipients {
            let mut button = outline(
                tr!("Share secrets with {name}", name = member_name),
                member_name.clone(),
                Intent::Cloud(Action::ToggleSecret(Some(*member_id))),
                cx,
            );
            if current == Some(*member_id) {
                button = button
                    .border_color(theme::accent())
                    .bg(theme::accent_fill());
            }
            secret_row = secret_row.child(button);
        }
    }
    rows.push(secret_row.into_any_element());
}
fn conflict_section(
    view: &CloudView,
    state: &State,
    cx: &mut Context<Shell>,
) -> Option<AnyElement> {
    orbist_trace::skip!("Render only; conflict resolution actions trace transitions");
    if view.sync.stalled != Some(Reason::Conflict) && state.conflicts.is_none() {
        return None;
    }
    let mut rows = Vec::new();
    if let Some(conflicts) = &state.conflicts {
        if conflicts.conflicts.is_empty() {
            rows.push(text(tr!("No conflicting fields remain.")));
        } else {
            for conflict in &conflicts.conflicts {
                rows.push(conflict_row(conflict, state, cx));
            }
            let ready = conflicts
                .conflicts
                .iter()
                .all(|c| state.choices.contains_key(&(c.category, c.field.clone())));
            if ready {
                rows.push(
                    row(tr!("Apply resolution"))
                        .child(primary(
                            tr!("Resolve conflicts"),
                            Intent::Cloud(Action::ApplyConflicts),
                            cx,
                        ))
                        .into_any_element(),
                );
            } else {
                rows.push(text(tr!("Select a side for every conflicting field.")));
            }
        }
    } else {
        rows.push(
            row(tr!("Conflicting changes detected"))
                .child(titled(
                    tr!("Conflicting changes detected"),
                    tr!("Inspect both sides before sync can continue."),
                ))
                .child(action(tr!("Review conflicts"), Action::LoadConflicts, cx))
                .into_any_element(),
        );
    }
    Some(section(tr!("Sync conflicts"), divided(rows)))
}

fn conflict_row(
    conflict: &orbist_protocol::cloud::ConflictView,
    state: &State,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Render only; conflict side selection traces on apply");
    let name = format!("{} · {}", category(conflict.category), conflict.field);
    let ours = conflict
        .ours
        .as_ref()
        .map_or_else(|| tr!("Missing").to_owned(), ToString::to_string);
    let theirs = conflict
        .theirs
        .as_ref()
        .map_or_else(|| tr!("Missing").to_owned(), ToString::to_string);
    let picked = state
        .choices
        .get(&(conflict.category, conflict.field.clone()))
        .copied();
    let mut keep_ours = outline(
        tr!("Keep ours ({field})", field = conflict.field),
        tr!("Keep ours"),
        Intent::Cloud(Action::ChooseSide(
            conflict.category,
            conflict.field.clone(),
            Side::Ours,
        )),
        cx,
    );
    if picked == Some(Side::Ours) {
        keep_ours = keep_ours
            .border_color(theme::accent())
            .bg(theme::accent_fill());
    }
    let mut use_theirs = outline(
        tr!("Use theirs ({field})", field = conflict.field),
        tr!("Use theirs"),
        Intent::Cloud(Action::ChooseSide(
            conflict.category,
            conflict.field.clone(),
            Side::Theirs,
        )),
        cx,
    );
    if picked == Some(Side::Theirs) {
        use_theirs = use_theirs
            .border_color(theme::accent())
            .bg(theme::accent_fill());
    }
    row(format!("{name} · {ours} · {theirs}"))
        .child(titled(
            name,
            tr!(
                "Ours: {ours} · Theirs: {theirs}",
                ours = ours,
                theirs = theirs
            ),
        ))
        .child(keep_ours)
        .child(use_theirs)
        .into_any_element()
}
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
    orbist_trace::skip!("Pure display text mapping for cloud failure reasons");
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
        Reason::Incompatible | Reason::Unsupported => {
            return tr!(
                "Incompatible service: this Orbist uses protocol v{local} (views v{floor}–v{local}). Update the older side.",
                local = orbist_protocol::HOME_MAJOR,
                floor = orbist_protocol::VIEW_FLOOR,
            );
        }
        Reason::Invalid => tr!("Invalid settings"),
        Reason::Unavailable => tr!("Service unavailable"),
    }
    .to_owned()
}
pub(super) fn time(seconds: u64) -> String {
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
    orbist_trace::skip!("Builds a page header");
    Head::new(name, lede)
}
pub fn summary(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Renders the local cloud summary without recording account details");
    let title = tr!("Personal cloud");
    let cloud = shell.sources().cloud();
    let status = cloud.as_ref().map_or_else(
        || tr!("Service unavailable").to_owned(),
        |view| {
            format!(
                "{} · {}",
                provider(view.routes.primary.kind),
                confirmed(view)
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
        .children(
            cloud
                .as_ref()
                .filter(|view| view.identity.issuer.is_some())
                .map(|view| account(view, &shell.pages.cloud, cx)),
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
fn inset(name: &'static str, intent: Intent, cx: &mut Context<Shell>) -> AnyElement {
    outline(name, name, intent, cx)
        .h(px(34.0))
        .gap(px(8.0))
        .border_color(theme::accent())
        .bg(theme::accent_fill())
        .child(keycap("⏎"))
        .into_any_element()
}
fn neutral(name: &'static str, intent: Intent, cx: &mut Context<Shell>) -> AnyElement {
    outline(name, name, intent, cx)
        .gap(px(8.0))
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
    orbist_trace::skip!("Computes primary action intent for Personal Cloud settings view");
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
                return Some(Intent::Cloud(Action::Start(device)));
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
    orbist_trace::skip!("Display names are local identity data");
    let title = tr!("Orbist account");
    let note = match view.identity.issuer {
        Some(Issuer::GitHub) => "GitHub",
        Some(Issuer::Google) => "Google",
        None => tr!("Optional for Local and self-hosting. Sign-in grants no device access."),
    };
    let note = match (&view.identity.display_name, view.identity.issuer) {
        (Some(name), Some(_)) => format!("{note} · {name}"),
        _ => note.to_owned(),
    };
    let mut line = row(format!("{title} · {note}")).child(titled(title, note));
    if view.identity.issuer.is_some() {
        line = line.child(action(
            tr!("Sign out"),
            Action::SignIn(SignInChoice::Skip),
            cx,
        ));
    } else if state.account {
        for (name, choice) in [
            (tr!("Continue with GitHub"), SignInChoice::GitHub),
            (tr!("Continue with Google"), SignInChoice::Google),
        ] {
            line = line.child(if crate::cloud::sign_in_enabled(view, &choice) {
                action(name, Action::SignIn(choice), cx)
            } else {
                disabled_sign_in(name)
                    .text_size(size_of(12.5))
                    .into_any_element()
            });
        }
        if let Some(note) = sign_in_note(view) {
            line = line
                .child(
                    control("signin-note", Role::Label, note)
                        .text_size(size_of(13.0))
                        .child(note),
                )
                .child(setup_steps("sign-in-setup", title, cx));
        }
    } else {
        line = line.child(action(tr!("Sign in"), Action::Account, cx));
    }
    line.into_any_element()
}
fn setup_rows(setup: &ProviderSetup, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    orbist_trace::skip!("Setup rows name files without reading their values");
    let kind = setup.kind;
    let note = if let Some(problem) = setup.problem {
        reason(problem)
    } else if setup.missing.is_empty() {
        tr!("Restart Orbist").to_owned()
    } else {
        let path = match kind {
            ProviderKind::OrbistManaged => "personal-cloud/managed/",
            ProviderKind::Cloudflare => "personal-cloud/cloudflare/",
            ProviderKind::Docker => "personal-cloud/docker/",
            ProviderKind::Local => "",
        };
        tr!(
            "Add {files} to {path} in the coordinator state directory. Restart Orbist.",
            files = setup.missing.join(", "),
            path = path
        )
    };
    let mut rows = vec![text(note)];
    if kind == ProviderKind::Cloudflare {
        rows.push(text(tr!("SQLite Durable Objects require \"SqliteObject\" in scopes and an empty sqlite-object file.")));
    }
    rows.push(
        row(provider(kind))
            .child(setup_steps("provider-setup", provider(kind), cx))
            .into_any_element(),
    );
    rows
}
fn storage(shell: &Shell, view: &CloudView, cx: &mut Context<Shell>) -> AnyElement {
    let state = &shell.pages.cloud;
    orbist_trace::skip!("Read-only setup hints contain no account values");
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
    } else if let Some(setup) = view.provider_setup.iter().find(|setup| setup.kind == kind) {
        rows.extend(setup_rows(setup, cx));
    } else if state.selected.is_some() && state.plan.is_none() && !state.account {
        if kind == ProviderKind::Cloudflare {
            rows.push(text(tr!("Authorize Workers Scripts Edit and D1 Edit in the Cloudflare vault. Select SQLite Durable Objects with sqlite-object. Restart to connect.")));
        } else if kind == ProviderKind::OrbistManaged {
            rows.push(text(tr!(
                "Managed unavailable. Configure a Managed endpoint and session."
            )));
        } else {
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
    orbist_trace::skip!("Render only; recovery and kit actions trace without exposing secrets");
    let state = &shell.pages.cloud;
    let title = tr!("Last confirmed copy");
    let value = confirmed(view);
    let mut rows = vec![
        row(format!("{title} · {value}"))
            .child(titled(title, value))
            .children(
                (state.preview.is_none() && view.sync.last.is_some())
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
    recovery_kit_rows(view, state, &mut rows, cx);
    locked_workspace_rows(shell, view, state, &mut rows, cx);
    if let Some(change) = &state.preview {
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
    if state.preview.is_none() {
        return section(tr!("Recovery"), card().child(columns(rows, 340.0)));
    }
    section(tr!("Recovery"), divided(rows))
}
fn memory_section(view: &CloudView, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Renders Machine memory scan controls and entries");
    let modes = [
        (
            tr!("Off").to_owned(),
            Intent::Cloud(Action::Scan(ScanMode::Off)),
        ),
        (
            tr!("Once").to_owned(),
            Intent::Cloud(Action::Scan(ScanMode::Once)),
        ),
        (
            tr!("Continuous").to_owned(),
            Intent::Cloud(Action::Scan(ScanMode::Continuous)),
        ),
    ];
    let selected = match view.inventory.mode {
        ScanMode::Off => 0,
        ScanMode::Once => 1,
        ScanMode::Continuous => 2,
    };
    let mut rows = vec![
        row(tr!("Collection mode"))
            .child(titled(
                tr!("Machine memory"),
                tr!("Opt in to remember safe machine capabilities"),
            ))
            .child(segmented(
                tr!("Collection mode"),
                modes.into(),
                selected,
                cx,
            ))
            .into_any_element(),
        row(tr!("Repository push"))
            .child(titled(
                tr!("Push to repository"),
                if view.inventory.push_opt_in {
                    tr!("Opted in to publish non-secret memory")
                } else {
                    tr!("Kept local until you opt in to push")
                },
            ))
            .child(outline(
                if view.inventory.push_opt_in {
                    tr!("Disable push")
                } else {
                    tr!("Opt in to push")
                },
                if view.inventory.push_opt_in {
                    tr!("Disable push")
                } else {
                    tr!("Opt in to push")
                },
                Intent::Cloud(Action::PushOptIn(!view.inventory.push_opt_in)),
                cx,
            ))
            .into_any_element(),
    ];
    for (item_id, label_text) in &view.inventory.items {
        rows.push(
            row(label_text.clone())
                .child(titled(label_text.clone(), ""))
                .child(outline(
                    tr!("Forget"),
                    tr!("Forget"),
                    Intent::Cloud(Action::ForgetMemory(*item_id)),
                    cx,
                ))
                .into_any_element(),
        );
    }
    section(tr!("Machine memory"), divided(rows))
}

fn recovery_kit_rows(
    view: &CloudView,
    state: &State,
    rows: &mut Vec<AnyElement>,
    cx: &mut Context<Shell>,
) {
    orbist_trace::skip!("Render only; recovery kit export UI without tracing secret material");
    if let Some(kit) = &state.exported_kit {
        rows.push(
            row(tr!("Recovery kit exported"))
                .child(titled(
                    tr!("Recovery kit"),
                    tr!("Shown once. Store this kit offline."),
                ))
                .child(mono(kit.clone(), 12.0))
                .child(action(tr!("Copy recovery kit"), Action::CopyKit, cx))
                .child(action(tr!("Done"), Action::ClearKit, cx))
                .into_any_element(),
        );
    } else if let Some((_, consent)) = state.kit_request {
        rows.push(
            row(tr!("Confirm offline storage"))
                .child(titled(
                    tr!("Confirm offline storage"),
                    tr!("I will keep this recovery kit offline and never ask Orbist to store it."),
                ))
                .child(switch(
                    tr!("Confirm offline storage"),
                    consent,
                    Intent::Cloud(Action::ToggleKitConsent),
                    cx,
                ))
                .into_any_element(),
        );
        rows.push(
            row(tr!("Export recovery kit"))
                .child(primary(
                    tr!("Export recovery kit"),
                    Intent::Cloud(Action::ExportKit),
                    cx,
                ))
                .child(action(tr!("Cancel"), Action::ClearKit, cx))
                .into_any_element(),
        );
    } else if view.kit_available {
        rows.push(
            row(tr!("Recovery kit"))
                .child(titled(
                    tr!("Recovery kit"),
                    tr!("Export a one-time offline key for workspace recovery."),
                ))
                .child(action(tr!("Request recovery kit"), Action::RequestKit, cx))
                .child(action(tr!("Retire kit"), Action::RetireKit, cx))
                .into_any_element(),
        );
    }
}

fn locked_workspace_rows(
    shell: &Shell,
    view: &CloudView,
    state: &State,
    rows: &mut Vec<AnyElement>,
    cx: &mut Context<Shell>,
) {
    orbist_trace::skip!("Render only; locked workspace unlock controls");
    for &ws in &view.identity.locked {
        let mut select_button = outline(
            tr!("Select locked workspace #{id}", id = number(ws)),
            tr!("Select isolated key"),
            Intent::Cloud(Action::SelectLocked(Some(ws))),
            cx,
        );
        if state.unlock_target == Some(ws) {
            select_button = select_button
                .border_color(theme::accent())
                .bg(theme::accent_fill());
        }
        rows.push(
            row(tr!("Locked workspace #{id}", id = number(ws)))
                .child(titled(
                    tr!("Locked workspace #{id}", id = number(ws)),
                    tr!("Unlock with a trusted device or matching recovery kit."),
                ))
                .child(select_button)
                .into_any_element(),
        );
    }
    if !view.identity.locked.is_empty() {
        let mut unlock_row = row(tr!("Unlock workspaces"))
            .child(titled(
                tr!("Unlock workspaces"),
                tr!("Account kit unlocks default workspaces. Isolated workspaces stay locked until their own kit is entered."),
            ))
            .child(field(tr!("Enter recovery kit"), &shell.forms.recovery_kit).w(px(220.0)))
            .child(outline(
                tr!("Unlock account workspaces"),
                tr!("Unlock with account kit"),
                Intent::Cloud(Action::UnlockWithKit {
                    workspace: Id::default(),
                    kit: String::new(),
                    isolated: false,
                }),
                cx,
            ));
        if let Some(target) = state.unlock_target {
            unlock_row = unlock_row.child(outline(
                tr!("Unlock selected workspace"),
                tr!("Unlock isolated workspace"),
                Intent::Cloud(Action::UnlockWithKit {
                    workspace: target,
                    kit: String::new(),
                    isolated: true,
                }),
                cx,
            ));
        }
        rows.push(unlock_row.into_any_element());
    }
    for &ws in &view.unlocked_workspaces {
        rows.push(
            row(tr!("Unlocked workspace #{id}", id = number(ws)))
                .child(titled(
                    tr!("Unlocked workspace #{id}", id = number(ws)),
                    tr!("Key verified on this computer."),
                ))
                .into_any_element(),
        );
    }
}

fn move_and_upgrade(body: &mut Vec<AnyElement>, view: &CloudView, cx: &mut Context<Shell>) {
    orbist_trace::skip!("Render the current move receipt and upgrade choices");
    if let Some(m) = &view.migration
        && !matches!(m.phase, Phase::Aborted | Phase::Cleaned)
    {
        let digest = m
            .digest
            .map_or_else(|| "—".into(), |d| orbist_cloud::hex(&d));
        body.push(fact(
            tr!("Workspace move"),
            format!(
                "{} → {} · {:?} · {}",
                provider(m.from.kind),
                provider(m.to.kind),
                m.phase,
                digest
            ),
        ));
        if let Some(reason) = &m.paused {
            body.push(text(reason.clone()));
        }
        let mut line = row(tr!("Workspace move")).child(action(
            tr!("Roll back move"),
            Action::RollbackMove(m.id),
            cx,
        ));
        if m.phase == Phase::Active {
            line = line.child(action(
                tr!("Delete retained source"),
                Action::Cleanup(ApprovedPrune {
                    id: m.id,
                    source: m.from,
                }),
                cx,
            ));
        } else {
            line = line.child(action(tr!("Resume move"), Action::ResumeMove(m.id), cx));
        }
        body.push(line.into_any_element());
    }
    if ProviderKind::SELF_HOSTED.contains(&view.routes.primary.kind) {
        let (label, choice) = if view.pinned {
            (tr!("Automatic upgrades"), UpgradeChoice::Automatic)
        } else {
            (tr!("Pin service version"), UpgradeChoice::Pin)
        };
        let mut line = row(label).child(action(label, Action::Upgrade(choice), cx));
        if let Some(id) = view.upgrade_id {
            line = line.child(action(
                tr!("Confirm breaking upgrade"),
                Action::Upgrade(UpgradeChoice::Confirm(id)),
                cx,
            ));
        }
        body.push(line.into_any_element());
    }
}

pub fn page(shell: &Shell, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    orbist_trace::skip!("Render only; Personal cloud settings board");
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
        move_and_upgrade(&mut body, &view, cx);
        body.push(network(&view, cx));
        body.push(storage(shell, &view, cx));
    }
    if state.selected.is_none() && !state.account && state.plan.is_none() {
        if state.preview.is_none() {
            for pending in &view.challenges {
                let detail = format!(
                    "{} · {} · #{}",
                    pending.target,
                    pending.role,
                    number(pending.id)
                );
                body.push(
                    row(detail.clone())
                        .child(text(detail))
                        .child(action(
                            tr!("Approve"),
                            Action::Approve(pending.device, pending.id),
                            cx,
                        ))
                        .into_any_element(),
                );
            }
            for device in &view.devices {
                let mut line = row(format!("{}-{}", device.name, number(device.id)))
                    .child(text(device.name.clone()));
                if state.revoking == Some(device.id) {
                    line = line
                        .child(text(tr!(
                            "Revoking rotates keys and rejects queued writes from this device."
                        )))
                        .child(action(tr!("Confirm revoke"), Action::Revoke(device.id), cx))
                        .child(action(tr!("Cancel"), Action::Cancel, cx));
                } else {
                    line = line.child(action(tr!("Revoke"), Action::ReviewRevoke(device.id), cx));
                }
                body.push(line.into_any_element());
            }
            if let Some(panel) = conflict_section(&view, state, cx) {
                body.push(panel);
            }
            body.push(policy(&view, state, cx));
            body.extend(limits(shell, &view, cx));
        }
        if view.routes.primary.kind != ProviderKind::Local
            || view.kit_available
            || !view.identity.locked.is_empty()
            || !view.unlocked_workspaces.is_empty()
            || state.exported_kit.is_some()
            || state.kit_request.is_some()
        {
            body.push(recovery(shell, &view, cx));
        }
        body.push(memory_section(&view, cx));
    }
    (head, body)
}

fn role(profile: Profile) -> &'static str {
    match profile {
        Profile::Personal => tr!("Personal"),
        Profile::Worker => tr!("Worker"),
        Profile::Restricted => tr!("Restricted"),
    }
}

fn connection(name: &str) -> String {
    if name == tr!("Offline") {
        tr!("Offline").to_owned()
    } else if name == tr!("Local") {
        tr!("This computer").to_owned()
    } else {
        tr!("Connected over {connection}", connection = name)
    }
}

fn lede(
    device: &Device,
    workspace: Option<&str>,
    session: Option<&SessionView>,
    sample: Option<&Sample>,
) -> String {
    let parts: Vec<String> = [
        session.map(|s| role(s.request.profile).to_owned()),
        workspace.map(str::to_owned),
        sample.map(|s| connection(s.connection)),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        device.status.clone()
    } else {
        parts.join(" · ")
    }
}

fn lowered(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(letters).collect()
    })
}

fn tight(line: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    line.min_h(px(46.0)).py(px(6.0))
}

fn glyph_row(glyph: &str, title: &str, sub: String, value: String) -> AnyElement {
    orbist_trace::skip!("Builds a device health row from values already read");
    let spoken = [title, sub.as_str(), value.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    tight(row(spoken))
        .child(crate::ui::common::glyph(glyph, 18.0, theme::muted()))
        .child(titled(title.to_owned(), sub).gap(px(0.0)))
        .children((!value.is_empty()).then(|| mono(value, 12.0).text_color(theme::muted())))
        .into_any_element()
}

fn status_rows(reading: &HealthView, sample: Option<&Sample>, newest: u64) -> Vec<AnyElement> {
    let mut note = vec![];
    if !reading.recommendation.is_empty() {
        note.push(crate::cloud::event(&reading.recommendation));
    }
    if !reading.power.is_empty() {
        note.push(lowered(&crate::cloud::event(&reading.power)));
    }
    let capacity = sample.map_or_else(
        || {
            tr!(
                "{agents} agent slots · {builds} build slots",
                agents = reading.agent_slots,
                builds = reading.build_slots
            )
        },
        |s| {
            tr!(
                "{agents} / {slots} agents · {builds} / {capacity} builds",
                agents = s.agents,
                slots = reading.agent_slots,
                builds = s.builds,
                capacity = reading.build_slots
            )
        },
    );
    let mut rows = vec![glyph_row(
        "pulse",
        tr!("Available"),
        note.join(" · "),
        capacity,
    )];
    if let Some(free) = reading.free_memory {
        let gb = free >> 10;
        let (sub, value) = sample.map_or_else(
            || (tr!("{free} MiB free", free = free), String::new()),
            |s| {
                (
                    tr!("{n} GB free", n = gb),
                    tr!(
                        "{used} / {total} GB used",
                        used = s.memory_gb.saturating_sub(gb),
                        total = s.memory_gb
                    ),
                )
            },
        );
        rows.push(glyph_row("monitor", tr!("Memory"), sub, value));
    }
    if let Some(s) = sample {
        let sub = if s.revision >= newest {
            tr!("Matches the workspace template.")
        } else {
            tr!("Behind the workspace template.")
        };
        rows.push(glyph_row(
            "check",
            tr!("Configuration applied"),
            sub.to_owned(),
            tr!("rev {n}", n = s.revision),
        ));
    }
    rows
}

fn work_link(work: &str, cx: &mut Context<Shell>) -> AnyElement {
    act(
        tr!("Open work: {work}", work = work),
        Intent::Open(SettingsTab::Projects),
        cx,
    )
    .justify_start()
    .h(px(18.0))
    .text_size(size_of(12.5))
    .text_color(theme::muted())
    .underline()
    .child(work.to_owned())
    .into_any_element()
}

fn event_row(entry: &str, cx: &mut Context<Shell>) -> AnyElement {
    let parts: Vec<&str> = entry.split(" · ").collect();
    let Some(work) = parts
        .last()
        .copied()
        .filter(|part| parts.len() >= 3 && part.contains(" / "))
    else {
        return text(crate::cloud::event(entry));
    };
    let time = crate::cloud::event(parts[0]);
    let title = crate::cloud::event(&parts[1..parts.len() - 1].join(" · "));
    tight(row(format!("{time} · {title} · {work}")))
        .child(icon("clock", 18.0, theme::muted()))
        .child(
            div()
                .flex_1()
                .min_w(px(150.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(size_of(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(work_link(work, cx)),
        )
        .child(mono(time, 11.5).text_color(theme::muted()))
        .into_any_element()
}

fn session_row(
    session: &SessionView,
    index: usize,
    sample: Option<&Sample>,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Renders Machine setup session summary row");
    let (title, glyph) = if session.ready {
        (tr!("Machine setup complete"), "check")
    } else {
        (tr!("Machine setup"), "terminal")
    };
    let sub = sample.map_or_else(
        || tr!("Machine setup").to_owned(),
        |_| {
            let done = if session.ready {
                STEPS
            } else {
                session.steps.len()
            };
            tr!(
                "Machine setup · {done} of {total} steps",
                done = done,
                total = STEPS
            )
        },
    );
    tight(row(title))
        .child(crate::ui::common::glyph(glyph, 18.0, theme::muted()))
        .child(titled(title, sub).gap(px(0.0)))
        .child(neutral(
            tr!("Open session"),
            Intent::Open(SettingsTab::MachineSetup(index)),
            cx,
        ))
        .into_any_element()
}

fn confirm_configuration(
    line: gpui::Stateful<gpui::Div>,
    account: &str,
    op: crate::configuration::Operation,
    index: usize,
    cx: &mut Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    use crate::configuration::Operation;
    orbist_trace::skip!("The review is read-only until the user confirms a change");
    let warning = match op {
        Operation::Rollback => {
            tr!("Restore previous managed files. Git history stays unchanged.")
        }
        _ => tr!("Update managed files on this computer. Local edits block replacement."),
    };
    line.child(titled(op.label(), warning))
        .child(outline(
            tr!("Cancel"),
            tr!("Cancel"),
            Intent::Open(SettingsTab::DeviceHealth(index)),
            cx,
        ))
        .child(outline(
            format!("{} · {account}", tr!("Confirm change")),
            tr!("Confirm change"),
            Intent::Configuration(account.to_owned(), op),
            cx,
        ))
}

fn configuration(shell: &Shell, index: usize, cx: &mut Context<Shell>) -> Option<AnyElement> {
    orbist_trace::skip!("Render only health for the connected local coordinator");
    let state = &shell.configuration;
    let local = shell.sources().local_configuration()?;
    if local.logins.is_empty() {
        return None;
    }
    let mut rows = vec![];
    if state.busy {
        rows.push(text(tr!("Checking configuration…")));
    } else {
        if state.local.as_ref() == Some(&local) {
            for reading in &state.rows {
                let account = &reading.account;
                let Some(report) = &reading.report else {
                    rows.push(text(tr!("Could not inspect {account}", account = account)));
                    continue;
                };
                let status = if reading.failed {
                    tr!("Change failed. Review revisions and local edits.")
                } else {
                    report.status()
                };
                let desired = report.desired_revision.chars().take(10).collect::<String>();
                let applied = if report.applied_revision.is_empty() {
                    "—".to_owned()
                } else {
                    report.applied_revision.chars().take(10).collect()
                };
                let revisions = tr!(
                    "Desired {desired} · Applied {applied}",
                    desired = desired,
                    applied = applied
                );
                let title = format!("{} · {account} · {status}", local.device);
                let mut line =
                    row(format!("{title} · {revisions}")).child(titled(title, revisions));
                let review = state.review.as_ref().filter(|(name, _)| name == account);
                if let Some((_, op)) = review {
                    line = confirm_configuration(line, account, *op, index, cx);
                } else if state.review.is_none() && reading.settings.is_some() {
                    for op in report.actions() {
                        line = line.child(outline(
                            format!("{} · {account}", op.label()),
                            op.label(),
                            Intent::ReviewConfiguration(account.clone(), op),
                            cx,
                        ));
                    }
                }
                rows.push(line.into_any_element());
                if let Some(settings) = &reading.settings {
                    for (value, source) in settings {
                        rows.push(
                            row(format!("{account} · {value} · {source}"))
                                .child(titled(value.clone(), source.clone()))
                                .into_any_element(),
                        );
                    }
                } else {
                    rows.push(text(tr!("Could not inspect {account}", account = account)));
                }
            }
        }
        let hint = if state.local.as_ref() == Some(&local) && rows.is_empty() {
            tr!("No approved configuration")
        } else if local.project.is_empty() {
            tr!("Global")
        } else {
            tr!("Current project")
        };
        rows.push(
            row(hint)
                .child(titled(hint, ""))
                .child(outline(
                    tr!("Check configuration"),
                    tr!("Check configuration"),
                    Intent::Open(SettingsTab::DeviceHealth(index)),
                    cx,
                ))
                .into_any_element(),
        );
    }
    Some(section(tr!("Configuration"), divided(rows)))
}

fn phone(device: &Device, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    orbist_trace::skip!("Renders the phone detail page; its actions dispatch traced intents");
    let name = &device.name;
    let contact = device
        .last_contact_ms
        .map_or_else(|| tr!("Unknown").to_owned(), |ms| time(ms / 1000));
    let approval = row(tr!("Device approval and revocation"))
        .child(titled(
            tr!("Device approval and revocation"),
            tr!("Lets this phone approve and revoke other devices."),
        ))
        .child(outline(
            format!("{name}: {}", tr!("Allow device approval and revocation")),
            tr!("Allow"),
            Intent::Device(name.clone(), DeviceAction::PhoneAuthority(true)),
            cx,
        ))
        .child(outline(
            format!("{name}: {}", tr!("Disable device approval and revocation")),
            tr!("Disable"),
            Intent::Device(name.clone(), DeviceAction::PhoneAuthority(false)),
            cx,
        ))
        .into_any_element();
    let remove = row(tr!("Remove this phone"))
        .child(titled(
            tr!("Remove this phone"),
            tr!("It must be paired again to reconnect."),
        ))
        .child(
            outline(
                format!("{name}: {}", tr!("Remove")),
                tr!("Remove"),
                Intent::Device(name.clone(), DeviceAction::Remove),
                cx,
            )
            .text_color(theme::lava()),
        )
        .into_any_element();
    (
        headline(name, &device.status),
        vec![
            section(
                tr!("Phone"),
                divided([
                    fact(tr!("Status"), device.status.clone()),
                    fact(tr!("Last contact"), contact),
                    fact(tr!("Address"), device.address.clone()),
                ]),
            ),
            section(tr!("Actions"), divided([approval, remove])),
        ],
    )
}

const STEPS: usize = 5;

#[allow(clippy::too_many_lines)]
pub fn health(shell: &Shell, index: usize, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    orbist_trace::skip!("health only builds view elements from current state and changes nothing");
    let sources = shell.sources();
    let board = sources.devices();
    let Some(device) = board.devices.get(index) else {
        return (
            headline(tr!("Devices"), ""),
            vec![text(tr!("Service unavailable"))],
        );
    };
    if device.phone {
        return phone(device, cx);
    }
    let name = &device.name;
    let Some(id) = device_id(sources, index) else {
        return (
            headline(name, &device.status),
            vec![text(tr!("No health readings available"))],
        );
    };
    let details = sources.cloud_details();
    let sample = details
        .samples
        .iter()
        .find_map(|(key, s)| (*key == id).then_some(s));
    let newest = details
        .samples
        .iter()
        .map(|(_, s)| s.revision)
        .max()
        .unwrap_or_default();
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
    let head = headline(
        name,
        &lede(device, details.workspace.as_deref(), session, sample),
    );
    let mut body = vec![];
    let mut rows = vec![];
    rows.extend(shell.pages.cloud.message.map(text));
    if let Some(reading) = sources
        .cloud()
        .and_then(|view| view.health.into_iter().find(|h| h.device == id))
    {
        if reading.stale || reading.last_contact.is_none() {
            rows.extend(metrics(&reading, sample));
        } else {
            rows.extend(status_rows(&reading, sample, newest));
        }
    }
    if rows.is_empty() {
        rows.push(text(tr!("No health readings available")));
    }
    body.push(section(tr!("Health"), divided(rows)));
    if let Some(outcome) = &shell.pages.cloud.last_maintenance {
        body.push(section(
            tr!("Maintenance"),
            divided([text(outcome.clone())]),
        ));
    } else if let Some((pending_dev, _)) = &shell.pages.cloud.pending_maintenance
        && *pending_dev == id
    {
        body.push(section(
            tr!("Maintenance"),
            divided([row(tr!("Confirm maintenance action"))
                .child(titled(
                    tr!("Confirm maintenance action"),
                    tr!("Confirm before running maintenance on this computer"),
                ))
                .child(primary(
                    tr!("Confirm"),
                    Intent::Cloud(Action::ConfirmMaintain),
                    cx,
                ))
                .child(action(tr!("Cancel"), Action::CancelMaintain, cx))
                .into_any_element()]),
        ));
    } else {
        body.push(section(
            tr!("Maintenance"),
            divided([row(tr!("Maintenance actions"))
                .child(titled(tr!("Maintenance"), ""))
                .child(action(
                    tr!("Drain"),
                    Action::PromptMaintain(id, orbist_protocol::cloud::Action::LimitConcurrency(0)),
                    cx,
                ))
                .child(action(
                    tr!("Resume"),
                    Action::PromptMaintain(id, orbist_protocol::cloud::Action::LimitConcurrency(4)),
                    cx,
                ))
                .child(action(
                    tr!("Reclaim cache"),
                    Action::PromptMaintain(
                        id,
                        orbist_protocol::cloud::Action::Reclaim(Id::default()),
                    ),
                    cx,
                ))
                .into_any_element()]),
        ));
    }
    if id == Id::default() {
        body.extend(configuration(shell, index, cx));
    }
    let mut rows = vec![];
    if let Some(history) = history {
        rows.extend(history_entries(history, cx));
    }
    if let Some(session) = session {
        rows.push(session_row(session, index, sample, cx));
    }
    if session.is_none() {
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

fn history_entries(history: &HistoryPage, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    history
        .entries
        .iter()
        .map(|entry| event_row(entry, cx))
        .collect()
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
fn choice_row(glyph: &str, title: &str, note: String, value: String) -> AnyElement {
    orbist_trace::skip!("Builds a setup choice row from values already read");
    tight(row(format!("{title} · {value}")))
        .child(crate::ui::common::glyph(glyph, 18.0, theme::muted()))
        .child(titled(title.to_owned(), note).gap(px(0.0)))
        .child(
            div()
                .flex_none()
                .h(px(30.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .rounded(px(8.0))
                .border_1()
                .border_color(theme::hairline_strong())
                .text_size(size_of(12.5))
                .font_weight(FontWeight::MEDIUM)
                .child(value),
        )
        .into_any_element()
}

fn pairing_frame(
    shell: &Shell,
    name: &str,
    session: &SessionView,
    sample: &Sample,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let workspace = shell
        .sources()
        .cloud_details()
        .workspace
        .unwrap_or_else(|| tr!("This workspace").to_owned());
    let target = tight(row(format!("{name} · {}", sample.phrase)))
        .child(icon("monitor", 18.0, theme::muted()))
        .child(
            titled(
                name.to_owned(),
                tr!("Found over {connection}", connection = sample.connection),
            )
            .gap(px(0.0)),
        )
        .child(mono(sample.phrase, 12.0).text_color(theme::muted()))
        .into_any_element();
    let template = choice_row(
        "folder",
        tr!("Template"),
        tr!(
            "Use {workspace}’s approved tools and settings.",
            workspace = workspace
        ),
        tr!("{workspace} defaults", workspace = workspace),
    );
    let access = choice_row(
        "shield",
        tr!("Role"),
        tr!("Run assigned work within its grants.").to_owned(),
        role(session.request.profile).to_owned(),
    );
    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(section(&workspace, divided([target, template, access])))
        .child(div().flex().justify_end().child(inset(
            tr!("Pair and set up"),
            Intent::Cloud(Action::Resume(session.id)),
            cx,
        )))
        .into_any_element()
}

fn segment(order: std::cmp::Ordering) -> gpui::Div {
    let line = div().w_full().h(px(3.0)).overflow_hidden().flex();
    match order {
        std::cmp::Ordering::Less => line.bg(theme::quiet()),
        std::cmp::Ordering::Equal => line
            .gap(px(4.0))
            .children((0..40).map(|_| div().flex_none().w(px(8.0)).h(px(3.0)).bg(theme::accent()))),
        std::cmp::Ordering::Greater => line.gap(px(3.0)).children((0..100).map(|_| {
            div()
                .flex_none()
                .size(px(3.0))
                .rounded_full()
                .bg(theme::idle())
        })),
    }
}

fn track(done: usize) -> AnyElement {
    let steps = [
        tr!("Pair"),
        tr!("Apply template"),
        tr!("Install tools"),
        tr!("Sign in"),
        tr!("Verify"),
    ];
    div()
        .flex()
        .gap(px(6.0))
        .px(px(22.0))
        .pb(px(18.0))
        .children(steps.into_iter().enumerate().map(|(i, step)| {
            let status = if i < done {
                format!("✓ {step}")
            } else {
                step.to_owned()
            };
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(segment(i.cmp(&done)))
                .child(
                    label(status.clone())
                        .text_size(size_of(12.0))
                        .text_color(if i == done {
                            theme::accent()
                        } else {
                            theme::muted()
                        })
                        .child(status),
                )
        }))
        .into_any_element()
}

fn paragraph(value: String) -> AnyElement {
    control(
        SharedString::from(value.clone()),
        Role::Label,
        value.clone(),
    )
    .px(px(22.0))
    .pb(px(16.0))
    .text_size(size_of(13.0))
    .line_height(size_of(19.5))
    .child(value)
    .into_any_element()
}

fn session_header(title: &str, session: &SessionView, login: bool) -> gpui::Stateful<gpui::Div> {
    orbist_trace::skip!("Renders Machine setup session header");
    let title = title.to_owned();
    let mark = div()
        .flex_none()
        .size(px(32.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(theme::accent())
        .shadow(super::super::stage::glow(
            theme::accent().opacity(0.35),
            14.0,
        ))
        .child(
            svg()
                .path(Provider::Codex.mark_path())
                .size(px(16.0))
                .text_color(theme::accent()),
        );
    control(
        SharedString::from(title.clone()),
        Role::Group,
        title.clone(),
    )
    .flex()
    .items_center()
    .gap(px(14.0))
    .px(px(22.0))
    .py(px(18.0))
    .child(mark)
    .child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(size_of(17.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .child(
                mono(
                    tr!("ENV-{id} · Orbist → Machine setup", id = number(session.id)),
                    11.5,
                )
                .text_color(theme::muted()),
            ),
    )
    .children((login && !session.ready).then(|| {
        control("attention", Role::Label, tr!("Attention"))
            .flex_none()
            .px(px(11.0))
            .py(px(5.0))
            .rounded_full()
            .bg(theme::accent().opacity(0.12))
            .text_color(theme::accent())
            .text_size(size_of(12.0))
            .child(tr!("Attention"))
    }))
}

#[allow(clippy::too_many_lines)]
fn session_card(
    shell: &Shell,
    name: &str,
    session: &SessionView,
    sample: Option<&Sample>,
    index: usize,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Renders Machine setup session card");
    let title = tr!("Machine setup · {name}", name = name);
    let login = crate::cloud::needs_login(session, sample);
    let header = session_header(&title, session, login);
    let mut parts = vec![header.into_any_element()];
    let mut next = None;
    if sample.is_none() {
        if session.step_details.is_empty() {
            parts.extend(
                session
                    .steps
                    .iter()
                    .map(|value| text(crate::cloud::event(value))),
            );
        } else {
            parts.extend(session.step_details.iter().map(|detail| {
                let mut line = format!("{} · {}", detail.label, detail.status);
                if let Some(blocker) = &detail.blocker {
                    line.push_str(" · ");
                    line.push_str(blocker);
                }
                text(line)
            }));
        }
        if let Some(next_action) = &session.next_action {
            parts.push(text(next_action.clone()));
        }
    }
    if session.ready {
        parts.push(paragraph(tr!("Setup complete").to_owned()));
    } else if login && !shell.pages.cloud.steps {
        parts.push(paragraph(if sample.is_some() {
            tr!(
                "Sign in to Codex on {name} to run assigned tasks there. Your login stays on {name}. I’ll verify the setup automatically.",
                name = name
            )
        } else {
            tr!(
                "Sign in on {name} to run assigned tasks. Verification follows automatically.",
                name = name
            )
        }));
        next = Some((tr!("Show sign-in steps"), Intent::Cloud(Action::Steps)));
    } else {
        if login && sample.is_none() {
            parts.push(paragraph(tr!(
                "Sign in to the local account on {name}. Credentials stay there.",
                name = name
            )));
        } else if login {
            parts.push(paragraph(tr!(
                "Sign in to Codex on {name}. Credentials stay there.",
                name = name
            )));
        }
        next = Some((
            tr!("Resume setup"),
            Intent::Cloud(Action::Resume(session.id)),
        ));
    }
    if sample.is_some() {
        let done = if session.ready {
            STEPS
        } else {
            session.steps.len()
        };
        parts.push(track(done));
    }
    parts.extend(shell.pages.cloud.message.map(text));
    parts.push(
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(10.0))
            .px(px(22.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(theme::hairline())
            .child(outline(
                tr!("View record"),
                tr!("View record"),
                Intent::Open(SettingsTab::DeviceHealth(index)),
                cx,
            ))
            .children(session.can_rollback.then(|| {
                outline(
                    tr!("Roll back"),
                    tr!("Roll back"),
                    Intent::Cloud(Action::Rollback(session.id)),
                    cx,
                )
            }))
            .children(next.map(|(name, intent)| inset(name, intent, cx)))
            .into_any_element(),
    );
    div()
        .flex()
        .flex_col()
        .rounded(px(16.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::raised())
        .shadow(super::super::stage::glow(theme::void().opacity(0.45), 24.0))
        .children(parts)
        .into_any_element()
}

fn setup(
    shell: &Shell,
    index: usize,
    name: &str,
    session: &SessionView,
    sample: Option<&Sample>,
    cx: &mut Context<Shell>,
) -> (Head, Vec<AnyElement>) {
    orbist_trace::skip!("Renders Machine setup detail page");
    let adding = if session.ready { None } else { sample };
    let head = if adding.is_some() {
        headline(
            tr!("Add a computer"),
            tr!("Confirm the same pairing phrase on both computers. This invitation works once."),
        )
    } else {
        headline(
            &tr!("Machine setup · {name}", name = name),
            tr!("Orbist → Machine setup"),
        )
    };
    let card = session_card(shell, name, session, sample, index, cx);
    let Some(sample) = adding else {
        return (head, vec![card]);
    };
    let after = div()
        .w_full()
        .max_w(px(640.0))
        .mx_auto()
        .child(section(tr!("After pairing · session card"), card))
        .into_any_element();
    (
        head,
        vec![pairing_frame(shell, name, session, sample, cx), after],
    )
}
