use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use anyhow::Context as _;
use orbist_domain::decisions::{DecisionCard, decision_order};
use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_engine::desktop;
use orbist_engine::execution::Harness;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{
    Capture, CardKind, CardView, Command, CrewStatus, DecisionView, LocalRequest, LocalView,
    MateView, NodeKey, PeerIdentity, RequestId, TailnetId,
};
use orbist_remote::cards::{CardChange, Unservable};
use orbist_store::{Change, Record, Scope, Store};

use crate::card::{Card, Chip};
use crate::cases::crew_card;
use crate::model::{
    Crewmate, Event, Failure, FirstMate, Notice, PodSize, Provider, Quota, Resume, ServiceNotice,
    Speaker, StoreRecovery, StoreRecoveryKind, Turn, Unsent, Workspace,
};
use crate::sources::SettingsSources;

mod cards;
mod diagnostics;
mod general;
mod link;
mod outbox;
mod prefs;
mod runs;
pub mod service;
mod settings;

pub use cards::{CardCursor, CardProjection, SourceCursor};
use link::{Link, State};
use prefs::Prefs;

const GLOBAL: &str = "global";
const PREFS: &str = "desktop";

#[must_use]
pub fn answers(directory: &Path) -> bool {
    orbist_trace::skip!("forwards liveness probe to link::answers without mutating state");
    link::answers(directory)
}

pub use orbist_headless::removal::data_dir;

fn downloads() -> anyhow::Result<PathBuf> {
    if let Some(chosen) = std::env::var_os("XDG_DOWNLOAD_DIR") {
        return Ok(chosen.into());
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .context("HOME is not set")?;
    Ok(PathBuf::from(home).join("Downloads"))
}

pub fn save_copy(folder: &Path, name: &str, into: &Path) -> Result<PathBuf, String> {
    let inside = Path::new(name)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    let source = folder.join(name);
    if !inside || !source.is_file() {
        return Err(tr!("This file is not on this computer").to_owned());
    }
    let file = Path::new(source.file_name().unwrap_or_default());
    let part = |part: Option<&std::ffi::OsStr>| {
        part.map_or_else(String::new, |part| part.to_string_lossy().into_owned())
    };
    let (stem, extension) = (part(file.file_stem()), part(file.extension()));
    fs::create_dir_all(into).map_err(|error| error.to_string())?;
    let mut number = 1_u32;
    loop {
        let mut name = match number {
            1 => stem.clone(),
            _ => format!("{stem} ({number})"),
        };
        if !extension.is_empty() {
            name = format!("{name}.{extension}");
        }
        let target = into.join(name);
        match fs::File::create_new(&target) {
            Ok(mut made) => {
                return fs::File::open(&source)
                    .and_then(|mut read| std::io::copy(&mut read, &mut made))
                    .map(|_| target)
                    .map_err(|error| error.to_string());
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn restore(link: &Link) -> Result<Coordinator, ReplicaError> {
    orbist_trace::skip!("Restores the read-only desktop mirror with the service lease identity");
    let (node_key, device_name) = link
        .mirror()
        .view
        .as_ref()
        .and_then(|view| view.fleet.home_device.clone())
        .unwrap_or_else(|| (NodeKey("local".to_owned()), "This computer".to_owned()));
    let identity = PeerIdentity {
        node_key,
        tailnet_id: TailnetId("local".to_owned()),
        device_name,
    };
    let address = SocketAddr::from(([127, 0, 0, 1], 0));
    Coordinator::restore(identity, address, link.records())
}

#[derive(Default)]
pub(crate) struct LiveFleetUi {
    pub(crate) discovery_open: bool,
    pub(crate) dismissed_offer: Option<String>,
    pub(crate) chosen_profile: Option<orbist_protocol::cloud::Profile>,
    pub(crate) discovered: Vec<orbist_protocol::fleet::DiscoveredDevice>,
    pub(crate) pairing: Option<orbist_protocol::fleet::PairingView>,
    pub(crate) configurations: Vec<orbist_protocol::fleet::MachineConfigurationView>,
    pub(crate) enrollment: Option<crate::flows::Enrollment>,
}

pub struct Home {
    link: Link,
    folder: PathBuf,
    key: OnceCell<Option<String>>,
    coordinator: RefCell<Coordinator>,
    desktop: Store,
    login_entry: Option<PathBuf>,
    installed_desktop: bool,
    prefs: RefCell<Prefs>,
    computer: String,
    upgrade: RefCell<Option<CardView>>,
    requests: RefCell<u64>,
    fleet_ui: RefCell<LiveFleetUi>,
    process_checks: RefCell<HashMap<String, String>>,
    vault_status: RefCell<Option<(&'static str, bool)>>,
    diagnostics: RefCell<diagnostics::State>,
}

impl Home {
    pub fn show_upgrade(&self, upgrade: Option<&orbist_engine::execution::Upgrade>) {
        orbist_trace::skip!("The updater records availability and dismissal of this notice");
        self.upgrade.replace(upgrade.map(desktop::upgrade_card));
    }

    pub fn open(folder: &Path) -> anyhow::Result<Rc<Self>> {
        orbist_trace::skip!("Marks the installed desktop; the link traces the connection");
        let data = folder.to_owned();
        let mut home = Self::supervised(folder, Box::new(move || service::find_or_start(&data)))?;
        let desktop = Rc::get_mut(&mut home).context("shared desktop during startup")?;
        desktop.installed_desktop = true;
        desktop.login_entry = general::login_entry();
        Ok(home)
    }

    pub fn connect(folder: &Path, served: &Path) -> anyhow::Result<Rc<Self>> {
        orbist_trace::skip!("The link worker records the connection outcome");
        let directory = served.to_owned();
        let home = Self::supervised(
            folder,
            Box::new(move || {
                anyhow::ensure!(link::answers(&directory), "the service is not running");
                Ok(service::Found {
                    directory: directory.clone(),
                    fallback: None,
                    kind: service::ServiceKind::External,
                })
            }),
        )?;
        Ok(home)
    }

    pub fn supervised(folder: &Path, start: link::Start) -> anyhow::Result<Rc<Self>> {
        orbist_trace::skip!("Reads the supervision flag and records nothing");
        fs::create_dir_all(folder)
            .with_context(|| format!("cannot create {}", folder.display()))?;
        orbist_trace::skip!("Initializes the local vault matcher before connecting");
        orbist_engine::execution::DeviceVault::new(folder).protect_output()?;
        let desktop = Store::open(&folder.join("desktop.redb"))?;
        let mut prefs: Prefs = desktop
            .records(Scope::Engine)?
            .into_iter()
            .find(|record| record.key == PREFS)
            .map(|record| serde_json::from_value(record.value))
            .transpose()
            .context("the saved desktop settings are unreadable")?
            .unwrap_or_default();
        prefs.upgrade_panels();
        let link = Link::new(start, folder.join("outbox.json"))?;
        let coordinator = restore(&link)?;
        let diagnostics = diagnostics::State::new(prefs.reporting, folder);
        Ok(Rc::new(Self {
            link,
            folder: folder.to_owned(),
            key: OnceCell::new(),
            coordinator: RefCell::new(coordinator),
            desktop,
            installed_desktop: false,
            login_entry: crate::autostart::entry(crate::autostart::current(), folder, None),
            prefs: RefCell::new(prefs),
            computer: "This computer".to_owned(),
            upgrade: RefCell::default(),
            requests: RefCell::new(0),
            fleet_ui: RefCell::default(),
            process_checks: RefCell::default(),
            vault_status: RefCell::default(),
            diagnostics: RefCell::new(diagnostics),
        }))
    }

    pub fn set_system1_scope(&self, scope: orbist_system1::Scope) {
        self.link.set_system1_scope(scope);
    }

    pub fn set_diagnostic_sink(
        &self,
        sink: Box<dyn orbist_engine::execution::disclosure::Outbound>,
    ) {
        orbist_trace::skip!("Configures the diagnostic outbound sink on Home");
        self.diagnostics.borrow_mut().set_sink(sink);
    }

    pub fn register_diagnostic_secret(&self, secret: secrecy::SecretString) {
        orbist_trace::skip!("Registers a secret canary with Home's diagnostic scrubber");
        self.diagnostics.borrow_mut().register_secret(secret);
    }

    pub fn send_usage_report(&self, account: &str, provider: &str, tokens: u64, time: u64) -> bool {
        orbist_trace::skip!("Delegates to diagnostics::State::send_usage which traces delivery");
        self.diagnostics
            .borrow_mut()
            .send_usage(account, provider, tokens, time)
    }

    fn persist_reporting(&self, active: bool) {
        orbist_trace::skip!("UsageLog records the destination-specific consent change");
        let directory = self.link.mirror().local_data.clone();
        let directory = directory.as_deref().unwrap_or(&self.folder);
        if let Err(error) =
            orbist_engine::execution::disclosure::UsageLog::set_reporting(directory, active)
        {
            orbist_trace::err!("Cannot save phone diagnostic consent: {error}");
        }
        self.change(|prefs| prefs.reporting = active);
    }

    pub(super) fn request_reporting(&self, on: bool) {
        orbist_trace::skip!(
            "Delegates to diagnostics::State::request_reporting which traces preview/disable"
        );
        let spends = desktop::spends(&self.coordinator()).unwrap_or_default();
        let (account, tokens) = spends.last().map_or_else(
            || ("local".to_owned(), 0),
            |spend| (spend.account.clone(), spend.cost),
        );
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let active = self
            .diagnostics
            .borrow_mut()
            .request_reporting(on, &account, "orbist", tokens, time);
        self.persist_reporting(active);
    }

    pub(super) fn approve_diagnostic_reporting(&self) {
        orbist_trace::skip!("Delegates to diagnostics::State::approve which traces approval");
        let active = self.diagnostics.borrow_mut().approve();
        self.persist_reporting(active);
    }

    pub(super) fn decline_diagnostic_reporting(&self) {
        orbist_trace::skip!("Delegates to diagnostics::State::decline which traces refusal");
        let active = self.diagnostics.borrow_mut().decline();
        self.persist_reporting(active);
    }

    pub(super) fn start_freeze_recording(&self) {
        match self.link.request(LocalRequest::StartFreeze {
            threshold_ms: 250,
            limit: 64,
        }) {
            Ok(orbist_protocol::LocalReply::Done) => {
                let mut state = self.diagnostics.borrow_mut();
                state.freeze_running = true;
                "Recording stalls".clone_into(&mut state.freeze_status);
                orbist_trace::event!("desktop.freeze_started");
            }
            Ok(orbist_protocol::LocalReply::Refused { reason }) | Err(reason) => {
                let mut state = self.diagnostics.borrow_mut();
                state.freeze_running = false;
                state.freeze_status = reason;
                orbist_trace::event!("desktop.freeze_refused");
            }
            Ok(_) => {}
        }
    }

    pub(super) fn stop_freeze_recording(&self) {
        match self.link.request(LocalRequest::StopFreeze) {
            Ok(orbist_protocol::LocalReply::FreezeStopped { stalls, dropped }) => {
                let mut state = self.diagnostics.borrow_mut();
                state.freeze_running = false;
                state.freeze_status = format!("{} stalls, {} dropped", stalls.len(), dropped);
                orbist_trace::event!("desktop.freeze_stopped", "stalls": stalls.len(), "dropped": dropped);
            }
            Ok(orbist_protocol::LocalReply::Refused { reason }) | Err(reason) => {
                let mut state = self.diagnostics.borrow_mut();
                state.freeze_running = false;
                state.freeze_status = reason;
                orbist_trace::event!("desktop.freeze_refused");
            }
            Ok(_) => {}
        }
    }

    pub(super) fn export_diagnostic_corpus(&self) {
        let path = self.folder.join("corpus.json");
        match self.link.request(LocalRequest::ExportCorpus {
            path: path.to_string_lossy().into_owned(),
        }) {
            Ok(orbist_protocol::LocalReply::CorpusExported { events, .. }) => {
                self.diagnostics.borrow_mut().corpus_status = format!("Exported {events} events");
                orbist_trace::event!("desktop.corpus_exported", "events": events);
            }
            Ok(orbist_protocol::LocalReply::Refused { reason }) | Err(reason) => {
                self.diagnostics.borrow_mut().corpus_status = reason;
                orbist_trace::event!("desktop.corpus_export_refused");
            }
            Ok(_) => {}
        }
    }

    pub fn settle(&self) {
        self.link.settle();
        self.reload();
    }

    #[must_use]
    pub fn coordinator(&self) -> std::cell::RefMut<'_, Coordinator> {
        self.coordinator.borrow_mut()
    }

    #[must_use]
    pub fn decisions(&self) -> Vec<DecisionView> {
        self.link
            .mirror()
            .view
            .as_ref()
            .map_or_else(Vec::new, |view| view.decisions.clone())
    }

    #[must_use]
    pub fn card_cursor(&self) -> CardCursor {
        orbist_trace::skip!(
            "Home::card_cursor is a pure read over its arguments and records nothing"
        );
        self.link.mirror().cards.cursor()
    }

    #[must_use]
    pub fn card_resume_from(&self) -> Option<SourceCursor> {
        orbist_trace::skip!(
            "Home::card_resume_from is a pure read over its arguments and records nothing"
        );
        self.link.mirror().cards.resume_from()
    }

    pub fn card_changes_since(
        &self,
        cursor: &CardCursor,
    ) -> Result<Vec<CardChange<CardView>>, Unservable> {
        orbist_trace::skip!("Read-only slice of the card change log");
        self.link.mirror().cards.catch_up(cursor)
    }

    pub fn reconcile_card_snapshot(
        &self,
        cursor: SourceCursor,
        cards: Vec<CardView>,
    ) -> Result<Vec<CardChange<CardView>>, Unservable> {
        orbist_trace::skip!(
            "Per-snapshot projection merge that runs on every sync and would flood the recording"
        );
        let mut mirror = self.link.mirror();
        let changes = mirror.cards.apply_snapshot(cursor, cards)?;
        if !changes.is_empty() {
            mirror.version += 1;
        }
        Ok(changes)
    }

    fn reload(&self) {
        orbist_trace::skip!("Rebuilds the read-only desktop mirror after service updates");
        match restore(&self.link) {
            Ok(coordinator) => *self.coordinator.borrow_mut() = coordinator,
            Err(error) => orbist_trace::err!("Cannot read what the Orbist service holds: {error}"),
        }
    }

    fn send(&self, request: &LocalRequest) -> Result<(), String> {
        self.link.send(request.clone(), None)
    }

    pub fn admit_shared_run(
        &self,
        identity: &str,
        workspace: &str,
        run: &str,
    ) -> Result<(), String> {
        orbist_trace::skip!("The host records admission without account or workspace labels");
        match self.link.request(LocalRequest::AdmitSharedRun {
            identity: identity.into(),
            workspace: workspace.into(),
            run: run.into(),
        })? {
            orbist_protocol::LocalReply::Done => {
                self.settle();
                Ok(())
            }
            _ => Err("Shared run not admitted".into()),
        }
    }

    pub fn export_data(&self, scopes: &[String]) -> Result<serde_json::Value, String> {
        orbist_trace::event!("desktop.export_data", "scopes": scopes.len());
        match self.link.request(LocalRequest::ExportData {
            scopes: scopes.to_vec(),
        })? {
            orbist_protocol::LocalReply::Output(value) => Ok(value),
            other => Err(format!("unexpected export reply: {other:?}")),
        }
    }

    pub fn preview_retain(&self, scope: &str, older_than: u64) -> Result<usize, String> {
        orbist_trace::skip!("Read-only retention preview query before destructive confirmation");
        match self.link.request(LocalRequest::PreviewRetain {
            scope: scope.to_owned(),
            older_than,
        })? {
            orbist_protocol::LocalReply::Output(value) => value["count"]
                .as_u64()
                .and_then(|count| usize::try_from(count).ok())
                .ok_or_else(|| "missing retention preview count".to_owned()),
            other => Err(format!("unexpected retention preview reply: {other:?}")),
        }
    }

    pub fn confirm_retain(
        &self,
        scope: &str,
        older_than: u64,
        confirm_scope: &str,
        confirm_older_than: u64,
    ) -> Result<usize, String> {
        orbist_trace::event!("desktop.confirm_retain", "older_than": older_than);
        match self.link.request(LocalRequest::ConfirmRetain {
            scope: scope.to_owned(),
            older_than,
            confirm_scope: confirm_scope.to_owned(),
            confirm_older_than,
        })? {
            orbist_protocol::LocalReply::Output(value) => value["removed"]
                .as_u64()
                .and_then(|count| usize::try_from(count).ok())
                .ok_or_else(|| "missing retention count".to_owned()),
            other => Err(format!("unexpected retention reply: {other:?}")),
        }
    }

    pub fn reset_data(&self, scopes: &[String], confirm_scopes: &[String]) -> Result<(), String> {
        orbist_trace::event!("desktop.reset_data", "scopes": scopes.len());
        match self.link.request(LocalRequest::ResetData {
            scopes: scopes.to_vec(),
            confirm_scopes: confirm_scopes.to_vec(),
        })? {
            orbist_protocol::LocalReply::Done => Ok(()),
            other => Err(format!("unexpected reset reply: {other:?}")),
        }
    }

    pub fn check_process_scope(
        &self,
        scope: &str,
        pid: u32,
    ) -> Result<orbist_fleet::Cleanup, String> {
        orbist_trace::event!("desktop.check_process");
        match self.link.request(LocalRequest::CheckProcess {
            pid,
            scope: scope.to_owned(),
        })? {
            orbist_protocol::LocalReply::Output(value) => {
                serde_json::from_value(value).map_err(|error| error.to_string())
            }
            other => Err(format!("unexpected process check reply: {other:?}")),
        }
    }

    pub fn set_heavy_config(
        &self,
        allowlist: Vec<String>,
        pre_hook: Option<String>,
        post_hook: Option<String>,
    ) -> Result<(), String> {
        orbist_trace::event!("desktop.set_heavy_config", "allowlist_len": allowlist.len());
        match self.link.request(LocalRequest::SetHeavyConfig {
            allowlist,
            pre_hook,
            post_hook,
        })? {
            orbist_protocol::LocalReply::Done => Ok(()),
            other => Err(format!("unexpected heavy config reply: {other:?}")),
        }
    }

    pub fn run_heavy(
        &self,
        task: &str,
        command: &str,
        effect: Option<String>,
    ) -> Result<orbist_engine::work::HeavyReport, String> {
        orbist_trace::event!("desktop.run_heavy");
        match self.link.request(LocalRequest::RunHeavy {
            task: task.to_owned(),
            command: command.to_owned(),
            effect,
        })? {
            orbist_protocol::LocalReply::Output(value) => {
                serde_json::from_value(value).map_err(|error| error.to_string())
            }
            other => Err(format!("unexpected heavy run reply: {other:?}")),
        }
    }

    pub fn service_report(&self) -> Result<serde_json::Value, String> {
        orbist_trace::skip!("Read-only background service and load report query");
        match self.link.request(LocalRequest::ServiceReport)? {
            orbist_protocol::LocalReply::Output(value) => Ok(value),
            other => Err(format!("unexpected service report reply: {other:?}")),
        }
    }

    pub fn run_service_action(&self, action: &str, confirmed: bool) -> Result<String, String> {
        orbist_trace::event!("desktop.run_service_action", "confirmed": confirmed);
        match self.link.request(LocalRequest::RunServiceAction {
            action: action.to_owned(),
            confirmed,
        })? {
            orbist_protocol::LocalReply::Output(value) => value["outcome"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "missing service action outcome".to_owned()),
            other => Err(format!("unexpected service action reply: {other:?}")),
        }
    }

    pub(crate) fn update_preferences(&self) -> crate::updates::Preferences {
        orbist_trace::skip!("Reads local preferences for startup");
        self.prefs.borrow().updates.clone()
    }

    pub(crate) fn save_updates(&self, settings: crate::updates::Preferences) {
        orbist_trace::event!("desktop.update_preferences", "channel": settings.channel.name(), "automatic": settings.automatic);
        self.change(|prefs| prefs.updates = settings);
    }

    fn change<T>(&self, edit: impl FnOnce(&mut Prefs) -> T) -> T {
        orbist_trace::skip!("Settings writes are traced by their intents");
        let mut prefs = self.prefs.borrow_mut();
        let outcome = edit(&mut prefs);
        let saved = serde_json::to_value(&*prefs)
            .map_err(anyhow::Error::from)
            .and_then(|value| {
                let record = Record {
                    scope: Scope::Engine,
                    key: PREFS.to_owned(),
                    updated_at: 0,
                    value,
                };
                Ok(self.desktop.apply(&[Change::Put(record)])?)
            });
        if let Err(error) = saved {
            orbist_trace::err!("Cannot save the desktop settings: {error:#}");
        }
        outcome
    }
}

const fn provider(harness: Harness) -> Provider {
    match harness {
        Harness::Claude => Provider::Claude,
        Harness::Codex => Provider::Codex,
        Harness::Antigravity => Provider::Antigravity,
        Harness::Cursor => Provider::Cursor,
        Harness::Grok => Provider::Grok,
        Harness::Pi => Provider::Pi,
    }
}

fn target(mate: &str) -> Option<NavigationTarget> {
    if mate == GLOBAL {
        return Some(NavigationTarget::Global);
    }
    let number = mate.strip_prefix("project/")?.parse().ok()?;
    Some(NavigationTarget::Project(ProjectId(number)))
}

fn append_review(note: &mut String, key: &str, review: &orbist_protocol::local::ReviewView) {
    use std::fmt::Write as _;
    orbist_trace::skip!("Format untrusted reports for the record without tracing their content");
    let state = if review.evidence.is_some() {
        "Reviewed"
    } else if review.ready {
        "Ready for review"
    } else {
        "Waiting for reports"
    };
    write!(
        note,
        "\n{state} · revision {} · {}",
        review.revision, review.brief
    )
    .ok();
    for report in &review.reports {
        write!(note, "\n{} · {}", report.task, report.body).ok();
        for item in &report.evidence {
            write!(note, "\n{item}").ok();
        }
    }
    if let Some(evidence) = &review.evidence {
        write!(note, "\nReviewer {key} · {evidence}").ok();
    }
}

fn task_card(row: &CardView, mate: &Crewmate, byline: &str, note: &str) -> Card {
    orbist_trace::skip!("Read-only presentation of task actions and review details");
    let mut card = if row.kind == CardKind::Outcome && mate.state != crate::model::CrewState::Landed
    {
        crew_card(mate)
    } else {
        cards::render(row, &mate.title, byline)
    };
    if row.kind == CardKind::Outcome
        && (note.starts_with("Awaiting review")
            || note.contains(" · Acceptance criteria · ")
            || note.contains(" · No automated check · "))
    {
        note.clone_into(&mut card.lead);
    }
    card
}

fn order_cards(
    cards: &mut [Card],
    source: &[(u64, CardView)],
    mate: &MateView,
    view: Option<&LocalView>,
) {
    orbist_trace::skip!(
        "order_cards is a pure decision or conversion and the caller records the outcome"
    );
    let decisions: Vec<_> = source
        .iter()
        .map(|(seq, card)| DecisionCard {
            id: &card.id,
            task_id: &card.task,
            created_at: *seq,
            urgent: matches!(
                card.kind,
                CardKind::Approval | CardKind::Attention | CardKind::Consent
            ),
            pending: !matches!(
                card.kind,
                CardKind::Outcome | CardKind::Evidence | CardKind::WhatsNew
            ),
            actionable: card.kind != CardKind::Unknown,
        })
        .collect();
    let order = decision_order(&decisions, |task| {
        mate.crew.iter().any(|item| item.task == task)
    });
    let ranks: HashMap<_, _> = order
        .into_iter()
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    cards.sort_by_key(|card| {
        let age_order = view
            .and_then(|v| {
                v.runs
                    .iter()
                    .find(|run| run.task == card.id && run.status == CrewStatus::Landed)
            })
            .map_or(0, |run| run.ended);
        (
            ranks.get(card.id.as_str()).copied().unwrap_or(usize::MAX),
            age_order,
        )
    });
}

fn classify_store_recovery(reason: &str) -> Option<StoreRecoveryKind> {
    orbist_trace::skip!("Pure classification of store startup failure text");
    if reason.contains("is newer than the supported schema") {
        Some(StoreRecoveryKind::Newer)
    } else if reason.contains("migration from schema") {
        Some(StoreRecoveryKind::Migration)
    } else if reason.contains("the store is damaged")
        || reason.contains("store database error")
        || reason.contains("manual recovery")
    {
        Some(StoreRecoveryKind::Damaged)
    } else {
        None
    }
}

fn project_steps(steps: &[orbist_protocol::PlanStepView]) -> (Vec<crate::model::PlanStep>, u8, u8) {
    orbist_trace::skip!("Pure projection of protocol plan steps for display");
    let projected: Vec<crate::model::PlanStep> = steps
        .iter()
        .map(|step| crate::model::PlanStep {
            id: step.id.clone(),
            title: step.title.clone(),
            state: runs::step_state_of(step.state),
            parents: step.parents.clone(),
        })
        .collect();
    let done = u8::try_from(
        projected
            .iter()
            .filter(|step| step.state == crate::card::StepState::Done)
            .count(),
    )
    .unwrap_or(u8::MAX);
    let total = u8::try_from(projected.len()).unwrap_or(u8::MAX);
    (projected, done, total)
}

pub struct LiveWorkspace {
    navigation: Option<desktop::Navigation>,
    home: Rc<Home>,
    first_mates: Vec<FirstMate>,
    cards: HashMap<String, Vec<Card>>,
    projected_cards: Vec<(u64, CardView)>,
    updates: HashMap<String, String>,
    notices: Vec<(Notice, String, String)>,
    quotas: Vec<Quota>,
    shown: Option<LocalView>,
    version: u64,
    service: Option<ServiceNotice>,
}

impl LiveWorkspace {
    #[must_use]
    pub fn new(home: Rc<Home>) -> Self {
        orbist_trace::skip!(
            "LiveWorkspace::new only builds an in-memory value and no transition happens"
        );
        home.reload();
        let (shown, projected_cards, version, service) = {
            let mirror = home.link.mirror();
            let service = match (mirror.state, &mirror.fallback) {
                (State::Connecting, _) => Some((
                    tr!("Connecting to the Orbist service…").to_owned(),
                    None,
                    false,
                )),
                (State::Restarting, _) => Some((
                    tr!("Restarting the Orbist service…").to_owned(),
                    None,
                    false,
                )),
                (State::Lost, _) => Some((
                    tr!("The Orbist service stopped. Reconnecting…").to_owned(),
                    None,
                    false,
                )),
                (State::Moved, _) => {
                    let text = match &mirror.moved_to {
                        Some(name) => tr!("Home moved to {name}", name = name),
                        None => tr!("Home moved").to_owned(),
                    };
                    Some((text, None, true))
                }
                (State::Connected, reason) => reason
                    .as_ref()
                    .map(|reason| (String::new(), Some(reason.clone()), false)),
            };
            let pauses = mirror.view.as_ref().map_or_else(Vec::new, |view| {
                view.mates
                    .iter()
                    .flat_map(|mate| &mate.crew)
                    .filter(|crew| {
                        view.runs.iter().any(|run| {
                            run.task == crew.task
                                && !matches!(run.status, CrewStatus::Landed | CrewStatus::Failed)
                        })
                    })
                    .map(|crew| crew.title.clone())
                    .collect()
            });
            let trace_notice = mirror
                .trace_notice
                .as_ref()
                .filter(|_| mirror.state == State::Connected);
            let service = service
                .or_else(|| trace_notice.map(|_| (String::new(), None, false)))
                .map(|(text, reason, reconnect)| {
                    let retry = reason.is_some() || trace_notice.is_some_and(|(_, retry)| *retry);
                    let mut text = reason.map_or(text, |reason| {
                        tr!(
                            "Could not join your tailnet: {reason}. Running on this computer only.",
                            reason = reason
                        )
                    });
                    if let Some((notice, _)) = trace_notice {
                        if !text.is_empty() {
                            text.push(' ');
                        }
                        text.push_str(notice);
                    }
                    ServiceNotice {
                        text,
                        retry,
                        reconnect,
                        pauses,
                    }
                });
            (
                mirror.view.clone(),
                mirror.cards.cards(),
                mirror.version,
                service,
            )
        };
        let navigation = desktop::navigation(&home.coordinator()).ok().flatten();
        let mut workspace = Self {
            navigation,
            home,
            first_mates: Vec::new(),
            cards: HashMap::new(),
            projected_cards,
            updates: HashMap::new(),
            notices: Vec::new(),
            quotas: Vec::new(),
            shown,
            version,
            service,
        };
        workspace.read();
        workspace
    }

    fn run(&self, key: &str) -> Option<&orbist_protocol::RunView> {
        self.shown.as_ref()?.runs.iter().find(|run| run.task == key)
    }

    fn crew_view(&self, key: &str) -> Option<&orbist_protocol::CrewView> {
        orbist_trace::skip!("Read-only lookup of a cached CrewView in the shown snapshot");
        self.shown
            .as_ref()?
            .mates
            .iter()
            .flat_map(|mate| &mate.crew)
            .find(|crew| crew.task == key)
    }

    fn read(&mut self) {
        let mut accounts = self.home.accounts();
        accounts.retain(|account| !account.paused);
        accounts.sort_by_key(|account| (account.sign_in.harness, !account.first_mate));
        accounts.dedup_by_key(|account| account.sign_in.harness);
        let mut metered: Vec<(Harness, String)> = accounts
            .into_iter()
            .map(|account| (account.sign_in.harness, account.sign_in.identity))
            .collect();
        for (harness, system) in desktop::system_logins(&mut self.home.coordinator()) {
            if metered.iter().all(|(known, _)| *known != harness) {
                metered.push((harness, system));
            }
        }
        metered.sort_by_key(|(harness, _)| *harness);
        self.quotas = metered
            .into_iter()
            .map(|(harness, identity)| Quota {
                provider: provider(harness),
                used_percent: self.home.meter(&identity).used,
            })
            .collect();
        let projects = desktop::projects(&self.home.coordinator()).unwrap_or_default();
        self.add_mate(NavigationTarget::Global, None);
        for project in &projects {
            self.add_mate(NavigationTarget::Project(project.id), Some(project));
        }
    }

    fn add_notices(&mut self, id: &str) {
        orbist_trace::skip!("Copies the shown notices of one mate for display only");
        let notices = self.shown.as_ref().map_or(&[][..], |view| &view.notices);
        for notice in notices.iter().filter(|notice| notice.mate == id) {
            let text = tr!(
                "{key}: {question}",
                key = &notice.task,
                question = &notice.id
            );
            let shown = Notice {
                id: notice.id.clone(),
                text,
            };
            self.notices
                .push((shown, id.to_owned(), notice.task.clone()));
        }
    }

    fn pin_output(&self, card: &Card) -> Result<(), String> {
        orbist_trace::skip!("pin_note traces the request before sending it");
        let mate = self
            .shown
            .as_ref()
            .and_then(|view| {
                let task = card.task.as_deref().unwrap_or(&card.id);
                view.mates
                    .iter()
                    .find(|mate| mate.crew.iter().any(|crew| crew.task == task))
                    .map(|mate| mate.id.clone())
            })
            .unwrap_or_else(|| GLOBAL.to_owned());
        self.pin_note(orbist_protocol::PinnedNoteView {
            id: format!("note/{}", card.id),
            task: card.task.clone().unwrap_or_else(|| card.id.clone()),
            mate,
            title: card.title.clone(),
            summary: card.lead.clone(),
            links: card
                .lead
                .split_whitespace()
                .filter(|word| word.starts_with("https://") || word.starts_with("http://"))
                .map(str::to_owned)
                .collect(),
            files: Vec::new(),
            pr: None,
        })
    }

    fn approval_request(id: String, answer: &str) -> (&'static str, LocalRequest) {
        orbist_trace::skip!("decide traces the selected approval action");
        if answer == "Always for this project" {
            (
                "approve_always",
                LocalRequest::ApproveAlways { approval: id },
            )
        } else {
            let allow = answer == "Allow once";
            (
                if allow { "approve" } else { "deny" },
                LocalRequest::Approve {
                    lifetime: orbist_protocol::local::ApprovalLifetime::Once,
                    approval: id,
                    allow,
                },
            )
        }
    }

    fn mcp_cards(&self, target: &NavigationTarget) -> Vec<Card> {
        orbist_trace::skip!("Projects pending MCP approvals into the global deck");
        if *target != NavigationTarget::Global {
            return Vec::new();
        }
        self.projected_cards
            .iter()
            .filter(|(_, row)| row.task == "mcp-proxy" && row.kind == CardKind::Approval)
            .map(|(_, row)| cards::render(row, "MCP", &self.home.computer))
            .collect()
    }

    fn add_mate(&mut self, target: NavigationTarget, project: Option<&desktop::Project>) {
        orbist_trace::skip!("Assembles a mate view from the already shown state for display only");
        let id = target.conversation().0;
        let view = self.shown.as_ref();
        let seen: Option<&MateView> =
            view.and_then(|view| view.mates.iter().find(|mate| mate.id == id));
        let mut crew = Vec::new();
        let mut cards = self.mcp_cards(&target);
        let project_title = project.map_or("Global", |project| project.settings.name.as_str());
        for (_, row) in self
            .projected_cards
            .iter()
            .filter(|(_, row)| row.task == id && row.kind == CardKind::Drift)
        {
            cards.push(cards::render(row, project_title, &self.home.computer));
            self.updates.insert(row.id.clone(), row.update.clone());
        }
        for task in seen.map_or(&[][..], |mate| &mate.crew) {
            let key = task.task.clone();
            let run = view.and_then(|view| view.runs.iter().find(|run| run.task == key));
            let state = runs::state_of(task.status);
            let mut note = if task.status == CrewStatus::Asking
                || (task.status == CrewStatus::Blocked && !task.note.is_empty())
            {
                task.note.clone()
            } else {
                runs::note_of(state, run)
            };
            if let Some(review) = &task.review {
                append_review(&mut note, &key, review);
            }
            let (steps, steps_done, steps_total) = project_steps(&task.steps);
            let copy_path = task
                .copy_path
                .clone()
                .or_else(|| run.and_then(|run| run.directory.clone()));
            let mate = Crewmate {
                key: key.clone(),
                title: task.title.clone(),
                provider: run.map_or(Provider::Claude, runs::provider_of),
                state,
                size: PodSize::Small,
                note,
                machine: self.home.computer.clone(),
                elapsed: run.map_or_else(String::new, runs::elapsed_of),
                files: String::new(),
                steps_done,
                steps_total,
                steps,
                dependencies: task.dependencies.clone(),
                copy_path,
            };
            let byline = format!(
                "{}-{key} · {}",
                self.home.prefs.borrow().task_key,
                mate.machine
            );
            let mut route = None;
            for (_, row) in self
                .projected_cards
                .iter()
                .filter(|(_, row)| row.task == key)
            {
                let mut card = task_card(row, &mate, &byline, &task.note);
                let details = route.get_or_insert_with(|| {
                    desktop::route_details(&mut self.home.coordinator(), &key).unwrap_or_default()
                });
                card.facts.extend(
                    details
                        .iter()
                        .map(|(name, value)| crate::card::fact(name, value)),
                );
                cards.push(card);
                self.updates.insert(row.id.clone(), row.update.clone());
            }
            crew.push(mate);
        }
        let history = seen
            .map_or(&[][..], |mate| &mate.history)
            .iter()
            .map(|text| Turn {
                speaker: Speaker::Captain,
                text: text.clone(),
            })
            .collect();
        if let Some(mate) = seen {
            order_cards(&mut cards, &self.projected_cards, mate, view);
        }
        let branch = project.and_then(working_branch);
        let recalled = seen.map_or_else(Vec::new, |mate| mate.recalled.clone());
        self.add_notices(&id);
        self.cards.insert(id.clone(), cards);
        self.first_mates.push(FirstMate {
            appearance: project.and_then(|p| p.settings.appearance),
            id,
            name: project.map_or_else(
                || "Global".to_owned(),
                |project| project.settings.name.clone(),
            ),
            folder: project.map(|project| project.folder.to_string_lossy().into_owned()),
            branch,
            purpose: project.map_or_else(
                || tr!("Everything that belongs to no one project").to_owned(),
                |project| project.settings.goal.clone(),
            ),
            crew,
            history,
            recalled,
        });
    }
}

fn working_branch(project: &desktop::Project) -> Option<String> {
    orbist_trace::skip!("Reads the selected repository branch for display");
    let repo = project
        .selected_repository
        .and_then(|index| project.repositories.get(index))
        .or_else(|| project.repositories.first())?;
    let working = orbist_engine::work::repository_info(repo).working_branch;
    (!working.is_empty()).then_some(working)
}

impl Workspace for LiveWorkspace {
    fn navigation(&self) -> Option<&desktop::Navigation> {
        orbist_trace::skip!("Read already projected route");
        self.navigation.as_ref()
    }
    fn keymap(&self) -> crate::keys::Keymap {
        orbist_trace::skip!("Reading private keyboard preferences");
        self.home.prefs.borrow().keymap.clone()
    }

    fn save_keymap(&self, keymap: &crate::keys::Keymap) {
        orbist_trace::skip!("Home persists preferences without tracing recorded keys");
        self.home.change(|prefs| prefs.keymap.clone_from(keymap));
    }

    fn first_mates(&self) -> &[FirstMate] {
        &self.first_mates
    }

    fn quotas(&self) -> &[Quota] {
        &self.quotas
    }

    fn computer(&self) -> &str {
        &self.home.computer
    }

    fn needs_first_run(&self) -> bool {
        !self.home.prefs.borrow().first_run_done
    }

    fn sources(&self) -> &dyn SettingsSources {
        &*self.home
    }

    fn card_update(&self, id: &str) -> Option<&str> {
        self.updates.get(id).map(String::as_str)
    }

    fn deck(&self, id: &str) -> Vec<Card> {
        orbist_trace::skip!("Read-only deck including the local installed release");
        let mut deck = self.cards.get(id).cloned().unwrap_or_default();
        if id == GLOBAL
            && let Some(row) = self.home.upgrade.borrow().as_ref()
        {
            deck.push(cards::render(row, "What’s New", &self.home.computer));
        }
        deck
    }

    fn resume(&self) -> Option<Resume> {
        let view = self.shown.as_ref()?;
        let drafts = view
            .mates
            .iter()
            .filter_map(|mate| Some((mate.id.clone(), mate.draft.clone()?)))
            .collect();
        let active = view.selected.conversation().0;
        Some(Resume {
            active,
            recent: self.home.prefs.borrow().recent.clone(),
            drafts,
        })
    }

    fn voice_model(&self) -> Option<PathBuf> {
        orbist_trace::skip!("Local model paths are private");
        Some(self.home.folder.join("ggml-tiny.bin"))
    }

    fn capture(&self, mate: &str, capture: Capture) -> bool {
        let text = match &capture {
            Capture::Typed(text) | Capture::Spoken(text) => text.clone(),
            Capture::Silence | Capture::FailedTranscription { .. } => String::new(),
        };
        let typed = matches!(capture, Capture::Typed(_));
        if self.store_recovery().is_some() {
            return false;
        }
        let Some(target) = target(mate) else {
            return false;
        };
        let number = {
            let mut requests = self.home.requests.borrow_mut();
            *requests += 1;
            *requests
        };
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let request_id = format!("desktop-{started}-{number}");
        let remote = orbist_trace::enabled() && self.home.link.mirror().remote;
        let command = Command::Ask {
            request: RequestId(request_id.clone()),
            target,
            capture,
        };
        let draft = (!text.is_empty()).then(|| (mate.to_owned(), text.clone()));
        let result = self.home.link.send(LocalRequest::Submit(command), draft);
        orbist_trace::event!(
            "desktop.ask",
            "mate": mate,
            "request": request_id,
            "remote": remote,
            "length": text.len(),
            "text": (typed && remote && result.is_ok()).then_some(text),
            "ok": result.is_ok()
        );
        if let Err(error) = &result {
            orbist_trace::err!("Cannot take the ask: {error}");
        }
        result.is_ok()
    }

    fn recent_completion(&self, key: &str) -> bool {
        orbist_trace::skip!("Board reads completion times from the current snapshot");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.run(key)
            .is_some_and(|run| run.ended > 0 && run.ended <= now && now - run.ended < 7 * 86400)
    }

    fn steer_target(&self, task: &str) -> Option<&str> {
        orbist_trace::skip!("Reads the attempt shown in the record");
        self.run(task)?.steer_target.as_deref()
    }

    fn steer_status(&self, task: &str) -> Option<&'static str> {
        orbist_trace::skip!("Read-only record receipt projection");
        if self.home.link.steering(task) {
            Some(tr!("Queued"))
        } else {
            self.run(task)?.steer_delivered.then_some(tr!("Delivered"))
        }
    }

    fn steer(&self, task: &str, target: &str, message: &str) -> Result<(), String> {
        if self.steer_target(task) != Some(target) || message.trim().is_empty() {
            return Err(tr!("Check the task and steering message").into());
        }
        let result = self.home.link.send(
            LocalRequest::SteerRun {
                task: task.into(),
                target: target.into(),
                message: message.into(),
            },
            None,
        );
        orbist_trace::event!("desktop.steer", "task": task, "queued": result.is_ok());
        result
    }

    fn save_draft(&self, mate: &str, text: &str) {
        orbist_trace::skip!("Draft text is private; storage failures go to the console");
        let Some(target) = target(mate).filter(|_| self.shown.is_some()) else {
            return;
        };
        let command = Command::SaveDraft {
            target,
            text: text.to_owned(),
        };
        if let Err(error) = self.home.send(&LocalRequest::Submit(command)) {
            orbist_trace::err!("Cannot keep the draft: {error}");
        }
    }

    fn viewing(&self, mate: &str, recent: &[String]) {
        orbist_trace::skip!("Navigation is traced by the shell");
        let Some(target) = target(mate).filter(|_| self.shown.is_some()) else {
            return;
        };
        if let Err(error) = self.home.send(&LocalRequest::Select { target }) {
            orbist_trace::err!("Cannot remember the view: {error}");
        }
        if self.home.prefs.borrow().recent != recent {
            self.home.change(|prefs| prefs.recent = recent.to_vec());
        }
    }

    fn task_tags(&self, key: &str) -> Vec<String> {
        orbist_trace::skip!("Reads cached task tags from the shown snapshot");
        self.crew_view(key).map_or_default(|crew| crew.tags.clone())
    }

    fn backlogged(&self, key: &str) -> bool {
        orbist_trace::skip!("Reads cached backlog flag from the shown snapshot");
        self.crew_view(key).is_some_and(|crew| crew.backlogged)
    }

    fn desktop_key(&self) -> Option<String> {
        let key = self
            .home
            .key
            .get_or_init(|| orbist_headless::desktop_key(&self.home.folder).ok());
        key.clone()
    }

    fn join_home(&self, link: &str) -> Result<(), String> {
        let result = orbist_headless::join_home(&self.home.folder, link);
        orbist_trace::event!("desktop.home_join", "ok": result.is_ok(),
            "error": result.as_ref().err().map(|e| e.kind().to_string()));
        result.map_err(|error| error.to_string())?;
        self.home.link.rejoin(self.home.folder.clone());
        Ok(())
    }

    fn leave_home(&self) {
        if !orbist_headless::joined_home(&self.home.folder) {
            return;
        }
        match orbist_headless::leave_home(&self.home.folder) {
            Ok(()) => {
                orbist_trace::event!("desktop.home_leave", "ok": true);
                self.home.link.rejoin(self.home.folder.clone());
            }
            Err(error) => {
                orbist_trace::event!("desktop.home_leave_failed", "error": error.to_string());
                orbist_trace::err!("Cannot leave the other computer: {error}");
            }
        }
    }

    fn home_failure(&self) -> Option<String> {
        self.home.link.mirror().refused.clone()
    }

    fn home_reached(&self) -> bool {
        let mirror = self.home.link.mirror();
        mirror.remote && mirror.state == State::Connected
    }

    fn finish_first_run(&self) {
        orbist_trace::event!("desktop.first_run_finished");
        self.home.change(|prefs| prefs.first_run_done = true);
    }

    fn knowledge_used(&self, key: &str) -> usize {
        orbist_trace::skip!("Reads projected knowledge count for one task");
        self.shown
            .as_ref()
            .and_then(|view| {
                view.mates
                    .iter()
                    .flat_map(|mate| &mate.crew)
                    .find(|crew| crew.task == key)
                    .map(|crew| crew.knowledge_used)
            })
            .unwrap_or(0)
    }

    fn picture_details(&self, name: &str) -> Option<String> {
        orbist_trace::skip!("Reads projected artifact metadata without disk reads");
        let detail = self
            .shown
            .as_ref()?
            .artifacts
            .iter()
            .find(|artifact| artifact.name == name)
            .and_then(|artifact| artifact.details.clone())?;
        (!detail.is_empty()).then_some(detail)
    }

    fn knowledge(&self) -> &[orbist_protocol::KnowledgeNodeView] {
        orbist_trace::skip!("Reads projected knowledge entries from the local view");
        self.shown.as_ref().map_or(&[][..], |view| &view.knowledge)
    }

    fn knowledge_collections(&self) -> &[orbist_protocol::KnowledgeCollectionView] {
        orbist_trace::skip!("Reads projected knowledge collections from the local view");
        self.shown
            .as_ref()
            .map_or(&[][..], |view| &view.collections)
    }

    fn artifacts(&self) -> &[orbist_protocol::ArtifactView] {
        orbist_trace::skip!("Reads projected artifacts from the local view");
        self.shown.as_ref().map_or(&[][..], |view| &view.artifacts)
    }

    fn task_trace(&self, key: &str) -> Option<&orbist_protocol::TaskTraceView> {
        orbist_trace::skip!("Reads projected task verification trace");
        self.shown
            .as_ref()?
            .mates
            .iter()
            .flat_map(|mate| &mate.crew)
            .find(|crew| crew.task == key)?
            .trace
            .as_ref()
    }

    fn save_knowledge(
        &self,
        id: &str,
        collection: &str,
        kind: orbist_protocol::KnowledgeKind,
        text: &str,
        source: &str,
    ) -> Result<(), String> {
        let result = self.home.send(&LocalRequest::SaveKnowledge {
            id: id.to_owned(),
            collection: collection.to_owned(),
            kind,
            text: text.to_owned(),
            source: source.to_owned(),
        });
        orbist_trace::event!("desktop.knowledge_save", "id": id, "ok": result.is_ok());
        result
    }

    fn remove_knowledge(&self, id: &str) -> Result<(), String> {
        let result = self
            .home
            .send(&LocalRequest::RemoveKnowledge { id: id.to_owned() });
        orbist_trace::event!("desktop.knowledge_remove", "id": id, "ok": result.is_ok());
        result
    }

    fn enable_knowledge_collection(&self, collection: &str, enabled: bool) -> Result<(), String> {
        let result = self.home.send(&LocalRequest::EnableKnowledgeCollection {
            collection: collection.to_owned(),
            enabled,
        });
        orbist_trace::event!(
            "desktop.knowledge_collection",
            "collection": collection,
            "enabled": enabled,
            "ok": result.is_ok()
        );
        result
    }

    fn save_artifact(&self, mate: &str, name: &str) -> Result<PathBuf, String> {
        let folder = self
            .first_mates
            .iter()
            .find(|known| known.id == mate)
            .and_then(|known| known.folder.as_deref())
            .ok_or_else(|| tr!("This file is not on this computer").to_owned())?;
        let into = downloads().map_err(|error| error.to_string())?;
        let result = save_copy(Path::new(folder), name, &into);
        orbist_trace::event!("desktop.artifact_save", "mate": mate, "ok": result.is_ok());
        result
    }

    fn decide(&self, card: &Card, answer: &str, replies: bool) -> Result<(), String> {
        if self
            .home
            .upgrade
            .borrow()
            .as_ref()
            .is_some_and(|row| row.id == card.id)
        {
            self.home.show_upgrade(None);
            return Ok(());
        }
        if self
            .projected_cards
            .iter()
            .any(|(_, row)| row.id == card.id && row.kind == CardKind::Unknown)
        {
            return Err("Unsupported card kind".into());
        }
        let id = card.id.clone();
        let question = self.updates.get(&card.id).filter(|_| replies);
        let (kind, request) =
            if card.chip == Chip::Attention && answer == "Rewind conversation only" {
                let (at, task) = id
                    .strip_prefix("rewind/")
                    .and_then(|key| key.split_once('/'))
                    .ok_or("Unknown checkpoint")?;
                (
                    "rewind",
                    LocalRequest::RewindConversation {
                        task: task.to_owned(),
                        at: at.parse().map_err(|_| "Unknown checkpoint")?,
                    },
                )
            } else if card.chip == Chip::Attention && answer == "Reconcile" {
                let row = self
                    .projected_cards
                    .iter()
                    .find(|(_, row)| row.id == id)
                    .ok_or("Effect no longer pending")?;
                let task = row.1.task.clone();
                let effect = id
                    .strip_prefix("effect/")
                    .and_then(|key| key.strip_suffix(&format!("/{task}")))
                    .ok_or("Unknown effect")?
                    .to_owned();
                ("reconcile", LocalRequest::ReconcileEffect { task, effect })
            } else if card.chip == Chip::Attention && answer == "Retry" {
                let task = id.strip_prefix("checkpoint/").unwrap_or(&id).to_owned();
                ("retry", LocalRequest::Retry { task })
            } else if card.chip == Chip::Merge
                && let Some(task) = id.strip_prefix("delivery/")
            {
                (
                    "deliver",
                    LocalRequest::Deliver {
                        task: task.to_owned(),
                        update: self.updates.get(&id).cloned().unwrap_or_default(),
                        action: answer.to_owned(),
                    },
                )
            } else if card.chip == Chip::RequiredAction {
                Self::approval_request(id, answer)
            } else if card.chip == Chip::Note && answer == "Pin to canvas" {
                self.pin_output(card)?;
                (
                    "pin_note",
                    LocalRequest::Decide {
                        card: id,
                        update: self.updates.get(&card.id).cloned().unwrap_or_default(),
                        answer: answer.to_owned(),
                    },
                )
            } else if let Some(question) = question
                && card.chip == Chip::Decision
            {
                (
                    "answer",
                    LocalRequest::Answer {
                        task: id,
                        question: question.clone(),
                        answer: answer.to_owned(),
                    },
                )
            } else {
                (
                    "decide",
                    LocalRequest::Decide {
                        card: id,
                        update: self.updates.get(&card.id).cloned().unwrap_or_default(),
                        answer: answer.to_owned(),
                    },
                )
            };
        let result = self.home.send(&request);
        orbist_trace::event!("desktop.decide", "card": &card.id, "kind": kind,
            "replies": replies, "ok": result.is_ok());
        result
    }

    fn notices(&self) -> Vec<Notice> {
        self.notices
            .iter()
            .map(|(notice, ..)| notice.clone())
            .collect()
    }

    fn follow(&self, notice: &str) -> Option<(String, String)> {
        let (_, mate, task) = self.notices.iter().find(|(known, ..)| known.id == notice)?;
        self.home
            .link
            .mirror()
            .view
            .as_ref()?
            .notices
            .iter()
            .find(|current| {
                current.id == notice && current.mate == *mate && current.task == *task
            })?;
        let request = LocalRequest::Follow {
            target: target(mate)?,
            task: task.clone(),
            notice: notice.to_owned(),
        };
        self.home.send(&request).ok()?;
        orbist_trace::event!(
            "desktop.notice_follow",
            "mate": mate,
            "task": task,
            "notice": notice
        );
        Some((mate.clone(), task.clone()))
    }

    fn notice_mate(&self, notice: &str) -> Option<String> {
        orbist_trace::skip!("Read-only lookup of the mate owning a notice");
        self.notices
            .iter()
            .find(|(known, ..)| known.id == notice)
            .map(|(_, mate, _)| mate.clone())
    }

    fn pinned_notes(&self, mate: &str) -> Vec<orbist_protocol::PinnedNoteView> {
        orbist_trace::skip!("Read-only projection of persisted pinned notes for a mate");
        self.shown.as_ref().map_or_else(Vec::new, |view| {
            view.pinned_notes
                .iter()
                .filter(|note| note.mate == mate)
                .cloned()
                .collect()
        })
    }

    fn pin_note(&self, note: orbist_protocol::PinnedNoteView) -> Result<(), String> {
        orbist_trace::event!("desktop.pin_note", "id": &note.id, "task": &note.task);
        self.home.send(&LocalRequest::PinNote { note })
    }

    fn unpin_note(&self, id: &str) -> Result<(), String> {
        orbist_trace::event!("desktop.unpin_note", "id": id);
        self.home
            .send(&LocalRequest::UnpinNote { id: id.to_owned() })
    }

    fn activity(&self, mate: &str) -> Vec<Event> {
        let Some(known) = self.first_mates.iter().find(|known| known.id == mate) else {
            return Vec::new();
        };
        let Some(view) = &self.shown else {
            return Vec::new();
        };
        known
            .crew
            .iter()
            .filter_map(|crew| {
                let run = view.runs.iter().find(|run| run.task == crew.key)?;
                runs::event_of(crew, run)
            })
            .collect()
    }

    fn pump(&self) -> bool {
        self.home.link.mirror().version != self.version
    }

    fn service(&self) -> Option<ServiceNotice> {
        self.service.clone()
    }

    fn connected(&self) -> bool {
        orbist_trace::skip!("Read-only check of the live link state");
        self.home.link.mirror().state == State::Connected
    }

    fn store_recovery(&self) -> Option<StoreRecovery> {
        orbist_trace::skip!("Pure classification of local service startup store errors");
        let reason = self.home.link.mirror().refused.clone()?;
        let kind = classify_store_recovery(&reason)?;
        Some(StoreRecovery {
            kind,
            detail: reason,
            preserved: self.home.folder.join("orbist.redb").display().to_string(),
        })
    }

    fn preview_retain(&self, scope: &str, older_than: u64) -> Result<usize, String> {
        orbist_trace::skip!("Delegates read-only retention preview to Home");
        self.home.preview_retain(scope, older_than)
    }

    fn confirm_retain(
        &self,
        scope: &str,
        older_than: u64,
        confirm_scope: &str,
        confirm_older_than: u64,
    ) -> Result<usize, String> {
        orbist_trace::skip!("Delegates confirmed retention to Home");
        self.home
            .confirm_retain(scope, older_than, confirm_scope, confirm_older_than)
    }

    fn reset_data(&self, scopes: &[String], confirm_scopes: &[String]) -> Result<(), String> {
        orbist_trace::skip!("Delegates confirmed reset to Home");
        self.home.reset_data(scopes, confirm_scopes)
    }

    fn retry_service(&self) {
        orbist_trace::event!("desktop.service_retry");
        self.home.link.retry();
    }

    fn unsent(&self) -> Option<Unsent> {
        let (words, key) = self.home.link.unsent()?;
        Some(Unsent { key, words })
    }

    fn resend(&self, key: &str) {
        orbist_trace::event!("desktop.outbox_resend");
        self.home.link.resend(key);
    }

    fn discard(&self, key: &str) {
        orbist_trace::event!("desktop.outbox_discard");
        self.home.link.discard(key);
    }

    fn failure(&self) -> Option<Failure> {
        let failure = self.home.link.mirror().failures.pop()?;
        orbist_trace::event!(
            "desktop.service_failure",
            "has_draft": failure.draft.is_some()
        );
        Some(Failure {
            text: tr!("The service refused: {error}", error = failure.error).to_owned(),
            draft: failure.draft,
            kept: failure.kept,
        })
    }

    fn login_mode(&self, mate: &str) -> String {
        desktop::login_mode(&mut self.home.coordinator(), mate)
            .unwrap_or_else(|_| "Auto".to_owned())
    }

    fn choose_login(&self, mate: &str, mode: &str) -> Result<(), String> {
        let result = self.home.send(&LocalRequest::ChooseLogin {
            agent: mate.to_owned(),
            mode: mode.to_owned(),
        });
        orbist_trace::event!("desktop.login_choose", "mate": mate, "mode": mode, "ok": result.is_ok());
        result
    }

    fn restore_checkpoint(&self, task: &str, at: u64) -> Result<(), String> {
        orbist_trace::event!("desktop.checkpoint_restore", "task":task);
        self.home.send(&LocalRequest::RestoreCheckpoint {
            task: task.to_owned(),
            at,
        })
    }

    fn recovery(&self, key: &str) -> Option<&orbist_protocol::RecoveryView> {
        self.run(key)?.recovery.as_ref()
    }

    fn tool_budget(&self, key: &str) -> Option<(usize, usize, bool)> {
        let run = self.run(key)?;
        Some((run.tools, run.tool_limit, run.tools_held))
    }

    fn refreshed(&self) -> Option<Rc<dyn Workspace>> {
        Some(Rc::new(Self::new(Rc::clone(&self.home))))
    }
}

#[cfg(test)]
mod tests {
    use orbist_domain::projects::NavigationTarget;
    use orbist_protocol::{CardKind, CardView, CrewStatus, CrewView, MateView};

    use super::order_cards;
    use crate::card::{Card, Chip};

    #[test]
    fn record_appends_review_evidence_in_report_order() {
        use orbist_protocol::local::{ReportView, ReviewView};
        let mut note = String::from("Done");
        let review = ReviewView {
            revision: 1,
            brief: "Check changes".into(),
            ready: false,
            reports: ["t2", "t1"]
                .map(|task| ReportView {
                    task: task.into(),
                    revision: 1,
                    body: "Changes".into(),
                    evidence: vec!["Checks passed".into()],
                })
                .into(),
            evidence: Some("Diff inspected".into()),
        };
        super::append_review(&mut note, "t3", &review);
        assert_eq!(
            note.lines().collect::<Vec<_>>(),
            [
                "Done",
                "Reviewed · revision 1 · Check changes",
                "t2 · Changes",
                "Checks passed",
                "t1 · Changes",
                "Checks passed",
                "Reviewer t3 · Diff inspected",
            ]
        );
    }

    fn crew_row(task: &str, title: &str, status: CrewStatus) -> CrewView {
        CrewView {
            review: None,
            knowledge_used: 0,
            trace: None,
            task: task.to_owned(),
            title: title.to_owned(),
            status,
            note: String::new(),
            dependencies: Vec::new(),
            ready: false,
            tags: Vec::new(),
            backlogged: false,
            steps: Vec::new(),
            copy_path: None,
        }
    }

    fn card_view(id: &str, task: &str, kind: CardKind, lead: &str, update: &str) -> CardView {
        CardView {
            id: id.to_owned(),
            task: task.to_owned(),
            kind,
            lead: lead.to_owned(),
            update: update.to_owned(),
            risk: None,
            command: None,
        }
    }

    #[test]
    fn order_cards_prioritizes_urgent_approvals_and_excludes_unauthorized_tasks() {
        let mate = MateView {
            id: "global".to_owned(),
            target: NavigationTarget::Global,
            name: "Global".to_owned(),
            login_mode: "Auto".to_owned(),
            draft: None,
            history: Vec::new(),
            recalled: Vec::new(),
            shared_instructions: String::new(),
            private_instructions: String::new(),
            spec_path: String::new(),
            crew: vec![
                crew_row("t1", "Question one", CrewStatus::Asking),
                crew_row("t2", "Outcome two", CrewStatus::Landed),
                crew_row("t3", "Approval three", CrewStatus::Working),
            ],
        };
        let projected = vec![
            (
                1,
                card_view("t1", "t1", CardKind::Question, "Need answer", "u1"),
            ),
            (
                2,
                card_view("t2", "t2", CardKind::Outcome, "Finished", "u2"),
            ),
            (
                3,
                card_view("a3", "t3", CardKind::Approval, "Approve", "a3"),
            ),
            (
                0,
                card_view(
                    "hidden",
                    "other-project-task",
                    CardKind::Approval,
                    "Hidden",
                    "hidden",
                ),
            ),
        ];
        let mut cards = vec![
            Card::new("t1", Chip::Decision, "Question one", "t1 · local"),
            Card::new("t2", Chip::Ended, "Outcome two", "t2 · local"),
            Card::new("a3", Chip::RequiredAction, "Approval three", "t3 · local"),
            Card::new("hidden", Chip::RequiredAction, "Hidden", "other · local"),
        ];
        order_cards(&mut cards, &projected, &mate, None);
        let ids: Vec<&str> = cards.iter().map(|card| card.id.as_str()).collect();
        assert_eq!(ids, ["a3", "t1", "t2", "hidden"]);
    }
}
