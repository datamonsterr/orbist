use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use orbist_domain::tasks::TaskId;
use orbist_engine::{
    desktop::{self, Ruled, RunState, Setup},
    execution::{self, Ask, Client, Programs, ToolServer, Turn},
    work,
};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{Command, LocalReply, LocalRequest, LocalView, Refusal};
use orbist_store::{Change, Record, Scope};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::{
    phone::{self, Door},
    remote::Desktops,
    settings,
    staged::Batch,
    tools,
    view::{self, EARLIER_PRINCIPAL, PRINCIPAL},
};

mod browser;
pub mod cloud;
mod delivery;
mod steering;
#[cfg(target_os = "linux")]
pub(crate) mod suspend;
pub(crate) mod trace;

type QuotaResult = (
    execution::Harness,
    String,
    Result<execution::HarnessSnapshot, String>,
);

mod webhook;
pub(crate) enum Report {
    Webhook(webhook::Delivery),
    Authorize(String, Sender<Result<(), orbist_protocol::Refusal>>),
    Session(String, String),
    Observation(String, execution::limits::Observation),
    Ask(String, Ask, Sender<bool>),
    Done(
        String,
        Arc<AtomicBool>,
        Result<Turn, execution::DriveError>,
        Option<Box<(execution::Operation, execution::System1Receipt)>>,
    ),
    SignIn,
    Quota(Instant, Vec<QuotaResult>),
    #[cfg(target_os = "linux")]
    BeforeSleep(tokio::sync::oneshot::Sender<()>),
}

impl Report {
    fn authority(&self, home: &Coordinator) -> Result<(), Refusal> {
        orbist_trace::skip!("Read-only caller check before processing service reports");
        match self {
            Self::Authorize(task, _) | Self::Ask(task, ..) | Self::Done(task, ..) => {
                home.check_caller(task)
            }
            Self::Observation(..)
            | Self::Webhook(_)
            | Self::Session(..)
            | Self::SignIn
            | Self::Quota(..) => Ok(()),
            #[cfg(target_os = "linux")]
            Self::BeforeSleep(_) => Ok(()),
        }
    }
}

fn authorize_launch(home: &mut Coordinator, task: &str) -> Result<(), Refusal> {
    orbist_trace::skip!("Recheck current limits at the driver spawn boundary");
    match desktop::machine::blocked(home, task) {
        Ok(None) => authorize_spawn(home, task),
        _ => Err(Refusal::Revoked),
    }
}

struct Reporter {
    task: String,
    reports: mpsc::UnboundedSender<Report>,
}

impl Client for Reporter {
    fn observer(&self) -> Box<dyn Fn(execution::limits::Observation) + Send> {
        orbist_trace::skip!("Forward live driver telemetry to the coordinator");
        let reports = self.reports.clone();
        let task = self.task.clone();
        Box::new(move |event| drop(reports.send(Report::Observation(task.clone(), event))))
    }
    fn started(&self, session: &str) {
        drop(
            self.reports
                .send(Report::Session(self.task.clone(), session.to_owned())),
        );
    }

    fn allow(&self, ask: &Ask) -> bool {
        let (answer, decided) = channel();
        let asked = Report::Ask(self.task.clone(), ask.clone(), answer);
        self.reports.send(asked).is_ok() && decided.recv().unwrap_or(false)
    }
}

type Waiter = Box<dyn FnOnce(bool)>;

const STOPPED: &str = "stopped";
const KEPT_KEYS: usize = 256;
const CAPTURE_EVERY: Duration = Duration::from_secs(2);
const SAMPLE_EVERY: Duration = Duration::from_secs(5);
const SWEEP_EVERY: Duration = Duration::from_secs(60);

#[cfg(test)]
thread_local! {
    static CRASH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn crash_point() {
    #[cfg(test)]
    assert!(!CRASH.get(), "injected crash");
}

pub(crate) struct Service {
    term: Option<u64>,
    data: PathBuf,
    programs: Programs,
    actions: ToolServer,
    batch: Batch,
    reports: mpsc::UnboundedSender<Report>,
    deferred: Vec<Report>,
    last_tick: Option<u64>,
    delivery: delivery::Queue,
    waiting: HashMap<String, Vec<Waiter>>,
    deliveries: crate::system1::Deliveries,
    proxies: crate::proxy_service::Proxies,
    stop_confirmation: Option<(String, u64, u64)>,
    stops: HashMap<String, Arc<AtomicBool>>,
    views: watch::Sender<LocalView>,
    door: Option<Door>,
    desktops: Option<Desktops>,
    captured: Instant,
    sampled: Instant,
    probes: crate::integrations::Probes,
    swept: Instant,
    quota_polled: Option<Instant>,
    quota_refreshing: bool,
    quota_transport: Arc<dyn execution::QuotaTransport>,
    recovery: view::Recovery,
    cloud: cloud::Runtime,
    browsers: browser::Sessions,
    sign_ins: crate::account_sign_in::SignIns,
    forges: crate::account_sign_in::forge::Forges,
    developer: bool,
    freeze: Option<orbist_engine::diagnostics::FreezeRecorder>,
}

fn developer_build() -> bool {
    orbist_trace::skip!("Pure compile-time check for development and alpha builds");
    cfg!(any(debug_assertions, feature = "alpha"))
        || env!("CARGO_PKG_VERSION").contains("-nightly")
        || env!("CARGO_PKG_VERSION").contains("-alpha")
}

fn now_millis() -> u64 {
    orbist_trace::skip!("Pure wall-clock millisecond read for freeze heartbeat");
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

fn export_corpus(home: &mut Coordinator, path: &Path) -> Result<usize, String> {
    if path.as_os_str().is_empty() {
        return Err("corpus export path cannot be empty".to_owned());
    }
    let traces = desktop::traces(home).map_err(|error| error.to_string())?;
    let mut events = Vec::new();
    let base_at = home.now().0;
    for (index, trace) in traces.into_iter().enumerate() {
        let id = u64::try_from(index + 1).unwrap_or(u64::MAX);
        events.push(orbist_store::DiagnosticEvent {
            version: 1,
            kind: orbist_store::EventKind::Dispatch,
            id,
            at: base_at.saturating_add(id),
        });
        let turns = desktop::turns(home, &trace.task.id.0).map_err(|error| error.to_string())?;
        let has_error = turns
            .iter()
            .any(|turn| turn.calls.iter().any(|call| call.failed));
        if has_error {
            events.push(orbist_store::DiagnosticEvent {
                version: 1,
                kind: orbist_store::EventKind::Error,
                id,
                at: base_at.saturating_add(id).saturating_add(1),
            });
        } else if trace.finished {
            events.push(orbist_store::DiagnosticEvent {
                version: 1,
                kind: orbist_store::EventKind::Supervision,
                id,
                at: base_at.saturating_add(id).saturating_add(1),
            });
        }
    }
    let count = events.len();
    let input = serde_json::to_value(&events).map_err(|error| error.to_string())?;
    orbist_store::Corpus::stage(path, &input, 1)
        .and_then(orbist_store::Corpus::publish)
        .map_err(|error| error.to_string())?;
    orbist_trace::event!("diagnostics.corpus_exported", "events": count);
    Ok(count)
}

fn refused(reason: &impl ToString) -> LocalReply {
    LocalReply::Refused {
        reason: reason.to_string(),
    }
}

fn done<E: ToString>(outcome: Result<(), E>) -> LocalReply {
    outcome.map_or_else(|error| refused(&error), |()| LocalReply::Done)
}

impl Service {
    pub(crate) fn start(
        home: &mut Coordinator,
        data: PathBuf,
        programs: Programs,
        actions: ToolServer,
        batch: Batch,
        cloud: cloud::Runtime,
    ) -> Result<(Self, mpsc::UnboundedReceiver<Report>), ReplicaError> {
        orbist_engine::execution::DeviceVault::new(&data)
            .protect_output()
            .map_err(|_| ReplicaError::Unconfirmed)?;
        desktop::load_policy(home, &data)?;
        crate::copies::sweep_saved(home, &data);
        let term = home.authority_generation();
        let (reports, received) = mpsc::unbounded_channel();
        #[cfg(target_os = "linux")]
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let sender = reports.downgrade();
            runtime.spawn(async move {
                if let Err(error) = suspend::listen(async move || {
                    let Some(reports) = sender.upgrade() else {
                        return false;
                    };
                    let (ready, received) = tokio::sync::oneshot::channel();
                    if reports.send(Report::BeforeSleep(ready)).is_err() {
                        return false;
                    }
                    let _ready =
                        tokio::time::timeout(std::time::Duration::from_secs(10), received).await;
                    true
                })
                .await
                {
                    orbist_trace::event!("recovery.suspend_unavailable");
                    orbist_trace::err!("Cannot watch for sleep: {error}");
                }
            });
        }
        if term.is_some() {
            let setup = Setup {
                data: &data,
                programs: &programs,
            };
            let recovered = desktop::recover_runs(home, setup);
            orbist_trace::event!("service.recovery", "success": recovered.is_ok());
            if let Err(error) = recovered {
                orbist_trace::err!("cannot recover the runs: {error}");
            } else {
                cloud.sample_health(home, 0);
            }
            if let Err(error) = adopt_selection(home) {
                orbist_trace::err!("cannot carry the selected conversation over: {error}");
            }
        }
        let mut recovery = view::Recovery::default();
        let (views, _) = watch::channel(view::read_with(home, Some(&mut recovery), Some(&cloud))?);
        let sign_ins = crate::account_sign_in::SignIns::default();
        webhook::listen(reports.downgrade());
        let quota_transport = Arc::new(execution::HarnessQuotaTransport::new(
            data.clone(),
            programs.clone(),
        ));
        let service = Self {
            last_tick: None,
            term,
            data,
            programs,
            actions,
            batch,
            reports,
            deferred: Vec::new(),
            delivery: delivery::Queue::default(),
            waiting: HashMap::new(),
            deliveries: crate::system1::Deliveries::default(),
            proxies: crate::proxy_service::Proxies::default(),
            stop_confirmation: None,
            stops: HashMap::new(),
            views,
            door: None,
            desktops: None,
            captured: Instant::now(),
            sampled: Instant::now(),
            probes: crate::integrations::Probes::default(),
            swept: Instant::now(),
            quota_polled: None,
            quota_refreshing: false,
            quota_transport,
            recovery,
            cloud,
            browsers: browser::Sessions::default(),
            sign_ins,
            forges: crate::account_sign_in::forge::Forges::default(),
            developer: developer_build(),
            freeze: None,
        };
        service.recheck_phone_diagnostics(home);
        Ok((service, received))
    }

    pub(crate) fn phone_devices(
        &mut self,
        home: &mut Coordinator,
        phone: &phone::Phone,
        channel: &str,
        args: &[Value],
    ) -> Result<Value, String> {
        use orbist_protocol::cloud::{Change, DeviceApproval, Id};
        orbist_trace::skip!(
            "Caller checks live pairing and device management grant. Cloud dispatch persists receipts."
        );
        if !phone.approve_identity || !self.may_publish(home) {
            return Err("Device management is disabled".into());
        }
        let view = self.cloud.read(home)?;
        if channel == "inf:devices:trust" && args.is_empty() {
            return Ok(
                json!({"devices":view.devices.iter().map(|d|json!({"id":d.id.get().to_string(),"name":d.name})).collect::<Vec<_>>(),"challenges":view.challenges.iter().map(|c|json!({"id":c.id.get().to_string(),"device":c.device.get().to_string(),"name":c.target,"role":c.role})).collect::<Vec<_>>(),"revision":view.revision}),
            );
        }
        let [arg] = args else {
            return Err("invalid arguments".into());
        };
        let id = |field: &str| {
            arg[field]
                .as_str()
                .and_then(|s| s.parse().ok())
                .and_then(|n| Id::new(n).ok())
                .ok_or("invalid device")
        };
        let device = id("device")?;
        let key = arg["key"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 64)
            .ok_or("missing key")?;
        let mut snapshot = view;
        snapshot.revision = arg["revision"].as_u64().ok_or("missing revision")?;
        let request = match channel {
            "inf:devices:approve" => LocalRequest::ApproveDevice(Change::new(
                &snapshot,
                DeviceApproval {
                    device,
                    challenge: id("challenge")?,
                },
            )),
            "inf:devices:revoke" => LocalRequest::RevokeDevice(Change::new(&snapshot, device)),
            _ => return Err("unsupported".into()),
        };
        let scoped = format!(
            "mobile/{}/{key}",
            phone::pairing_id(&phone.pin, &phone.grant)
        );
        match self.cloud.handle(
            home,
            &request.keyed(scoped),
            &self.data,
            &cloud::Caller::owner(),
        ) {
            LocalReply::Done => {
                self.refresh(home);
                Ok(json!({"ok":true}))
            }
            _ => Err("refused".into()),
        }
    }

    pub(crate) fn door(&self) -> Option<&Door> {
        self.door.as_ref()
    }

    pub(crate) fn open_desktops(&mut self, desktops: Desktops) {
        self.desktops = Some(desktops);
    }

    pub(crate) fn reaches_desktops(&self) -> bool {
        self.desktops.is_some()
    }

    pub(crate) fn network_mode(&self) -> orbist_cloud::NetworkMode {
        orbist_trace::skip!("Pure read of the current NetworkMode");
        self.cloud.network_gate.mode()
    }

    pub(crate) fn network_gate(&self) -> cloud::NetworkGate {
        orbist_trace::skip!("Clones the shared watch handle for NetworkMode listeners");
        self.cloud.network_gate.clone()
    }

    fn sync_network_door(&mut self) {
        let allows = self.cloud.network_gate.allows_network();
        if let Some(door) = &mut self.door {
            door.sync_network(allows);
        } else {
            orbist_trace::skip!("Phone discovery door is not open on this service");
        }
    }

    pub(crate) fn open_door(&mut self, mut door: Door) {
        orbist_trace::event!(
            "service.open_door",
            "allows_network": self.cloud.network_gate.allows_network()
        );
        door.sync_network(self.cloud.network_gate.allows_network());
        self.door = Some(door);
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.data
    }

    fn recheck_phone_diagnostics(&self, home: &mut Coordinator) {
        orbist_trace::skip!(
            "Delegates to phone::diagnostics::flush which traces refusals and deliveries"
        );
        if self.may_publish(home)
            && let Ok(scrubber) = execution::Scrubber::new(std::iter::empty())
        {
            let settings = execution::disclosure::UsageLog::settings(&self.data);
            let mut sink = execution::disclosure::UsageLog(self.data.clone());
            if let Err(error) = phone::diagnostics::flush(home, &settings, &scrubber, &mut sink) {
                orbist_trace::err!("Cannot flush phone diagnostics: {error}");
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn set_developer(&mut self, enabled: bool) {
        orbist_trace::skip!("Test-only toggle to exercise normal vs development/alpha gating");
        self.developer = enabled;
    }

    pub(crate) fn may_publish(&self, home: &Coordinator) -> bool {
        orbist_trace::skip!(
            "Check the generation that opened this service at each output boundary"
        );
        home.may_publish(self.term)
    }

    pub(crate) fn stale(home: &Coordinator) -> LocalReply {
        orbist_trace::skip!("Formats a refusal for a stale authority without logging addresses");
        let leader = home.redirect();
        if leader.is_empty() {
            refused(&Refusal::StaleGeneration)
        } else {
            refused(&orbist_fleet::SessionError::NotLeader { leader })
        }
    }

    fn publish_reply(
        &self,
        home: &Coordinator,
        reply: oneshot::Sender<LocalReply>,
        answer: LocalReply,
    ) {
        orbist_trace::skip!(
            "Reply payloads are sensitive and already covered by service request traces"
        );
        let read_only = matches!(answer, LocalReply::View(_) | LocalReply::Records { .. });
        reply
            .send(
                if self.may_publish(home) || (self.term.is_none() && read_only) {
                    answer
                } else {
                    Self::stale(home)
                },
            )
            .ok();
    }

    pub(crate) fn views(&self) -> watch::Receiver<LocalView> {
        self.views.subscribe()
    }

    pub(crate) fn signing_in(&self) -> bool {
        orbist_trace::skip!("Read-only check of open sign-ins for the idle check");
        self.sign_ins
            .views()
            .into_iter()
            .chain(self.forges.views())
            .any(|view| view.state == orbist_protocol::AccountSignInState::Waiting)
    }

    fn setup(&self) -> Setup<'_> {
        Setup {
            data: &self.data,
            programs: &self.programs,
        }
    }

    pub(crate) fn advance(&mut self, home: &mut Coordinator) {
        orbist_trace::skip!("Service loop delegates to traced delivery and run transitions");
        if let Some(freeze) = &mut self.freeze {
            freeze.heartbeat(now_millis());
        }
        for (task, stop) in &self.stops {
            if !stop.load(Ordering::SeqCst) && home.check_caller(task) == Err(Refusal::Revoked) {
                stop.store(true, Ordering::SeqCst);
                let prefix = format!("{task}/");
                self.waiting.retain(|id, _| !id.starts_with(&prefix));
                if let Err(error) = execution::request_stop(&mut desktop::Journal(home), task) {
                    orbist_trace::err!("cannot record revocation: {error}");
                }
            }
        }
        for report in std::mem::take(&mut self.deferred) {
            self.take(home, report);
        }
        self.poll_quota(home);
        let now = now_millis();
        if self.may_publish(home) && self.last_tick != Some(now / 60_000) {
            self.last_tick = Some(now / 60_000);
            if desktop::run_rules(home, now, &[]).is_err() {
                orbist_trace::event!("rule.tick_failed");
            }
        }
        let orders = desktop::prepare_runs(home, self.setup()).unwrap_or_else(|error| {
            orbist_trace::event!("service.prepare_error");
            orbist_trace::err!("cannot start the runs: {error}");
            Vec::new()
        });
        for mut order in orders {
            let mut actions = self.actions.clone();
            actions
                .arguments
                .extend(["--agent".to_owned(), order.task.clone()]);
            order.serve_actions(&actions);
            self.stops.insert(order.task.clone(), order.stop_switch());
            let reporter = Reporter {
                task: order.task.clone(),
                reports: self.reports.clone(),
            };
            thread::spawn(move || {
                let outcome = desktop::drive_checked(&order, &reporter, || {
                    let (answer, decision) = channel();
                    let request = Report::Authorize(reporter.task.clone(), answer);
                    let denied = || {
                        std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            orbist_protocol::Refusal::Revoked,
                        )
                    };
                    reporter.reports.send(request).map_err(|_| denied())?;
                    decision.recv().map_err(|_| denied())?.map_err(|reason| {
                        std::io::Error::new(std::io::ErrorKind::PermissionDenied, reason)
                    })
                });
                drop(reporter.reports.send(Report::Done(
                    reporter.task.clone(),
                    order.stop_switch(),
                    outcome,
                    order.delivery,
                )));
            });
        }
        if self.captured.elapsed() >= CAPTURE_EVERY {
            self.capture(home);
        }
        if self.sampled.elapsed() >= SAMPLE_EVERY {
            self.cloud.sample_health(home, self.stops.len());
            self.sampled = Instant::now();
        }
        if self.swept.elapsed() >= SWEEP_EVERY {
            self.swept = Instant::now();
            self.probes.start(home, &self.data);
            crate::system1::sweep(&self.data);
            if orbist_net::system_socket().is_some() {
                settings::probe_discovery(home);
            }
        }
        if let Err(reason) = self.cloud.poll_inventory(home, &self.data) {
            orbist_trace::event!("inventory.paused");
            orbist_trace::err!("Inventory paused. {reason}");
        }
        cloud::Runtime::sync_remote_health(home);
        self.probes.finish(home);
        self.cloud.advance(home);
        self.cloud.auto_sync(home);
        self.sign_ins.settle(home);
        self.forges.settle(home);
        if self.may_publish(home)
            && self
                .delivery
                .advance(home, &self.data, &self.programs)
                .is_err()
        {
            orbist_trace::event!("delivery.storage_error");
        }
        self.sync_network_door();
        self.recheck_phone_diagnostics(home);
        self.refresh(home);
    }

    #[cfg(test)]
    pub(crate) fn set_quota_transport(&mut self, transport: Arc<dyn execution::QuotaTransport>) {
        orbist_trace::skip!("Test-only quota transport injection");
        self.quota_transport = transport;
    }

    #[cfg(test)]
    pub(crate) fn reset_quota_poll(&mut self) {
        orbist_trace::skip!("Test-only quota poll timer reset");
        self.quota_polled = None;
    }

    fn poll_quota(&mut self, home: &mut Coordinator) {
        if self.quota_refreshing
            || self.quota_polled.is_some_and(|polled| {
                polled.elapsed() < Duration::from_millis(execution::quota_ttl_ms() / 2)
            })
        {
            return;
        }
        if !self.cloud.network_gate.allows_network() {
            self.quota_polled = Some(Instant::now());
            mark_quota_stale(home);
            orbist_trace::event!(
                "network.blocked",
                "surface": "quota",
                "mode": "offline"
            );
            return;
        }
        let started = Instant::now();
        self.quota_polled = Some(started);
        let targets = quota_targets(home);
        if targets.is_empty() {
            return;
        }
        self.quota_refreshing = true;
        let transport = Arc::clone(&self.quota_transport);
        let reports = self.reports.clone();
        orbist_trace::event!("quota.poll_started", "accounts": targets.len());
        thread::spawn(move || {
            let results = targets
                .into_iter()
                .map(|(harness, account)| {
                    let outcome = transport.read_snapshot(harness, &account, false);
                    (harness, account, outcome)
                })
                .collect();
            drop(reports.send(Report::Quota(started, results)));
        });
    }

    fn refresh_quota(&mut self, home: &mut Coordinator) -> LocalReply {
        if !self.cloud.network_gate.allows_network() {
            mark_quota_stale(home);
            self.quota_polled = Some(Instant::now());
            orbist_trace::event!(
                "network.blocked",
                "surface": "quota",
                "mode": "offline"
            );
            return refused(&"Network access is disabled in offline mode");
        }
        orbist_trace::event!("quota.manual_refresh");
        if let Err(error) = desktop::refresh_account_versions(home, &self.programs) {
            return refused(&error);
        }
        let targets = quota_targets(home);
        let results: Vec<QuotaResult> = targets
            .into_iter()
            .map(|(harness, account)| {
                let outcome = self.quota_transport.read_snapshot(harness, &account, true);
                (harness, account, outcome)
            })
            .collect();
        apply_quota_results(home, results, view::millis());
        self.quota_polled = Some(Instant::now());
        LocalReply::Done
    }

    pub(crate) fn advance_home_moves(home: &mut Coordinator) {
        orbist_trace::skip!(
            "Periodic home move advancement; individual transitions trace in Coordinator"
        );
        let Ok(moves) = home.home_moves() else {
            return;
        };
        let local_name = home.identity().device_name.clone();
        let now = view::millis();
        for mut moving in moves {
            if moving.status != orbist_fleet::MoveStatus::Active {
                continue;
            }
            if moving.target == local_name
                && moving.step == orbist_fleet::MoveStep::Startup
                && home.authority_generation().is_some()
            {
                if let Err(error) = home.finish_home_move(&mut moving) {
                    orbist_trace::event!("fleet.home_move_finish_failed");
                    orbist_trace::err!("cannot finish home move: {error}");
                }
            } else if moving.source == local_name && home.authority_generation().is_some() {
                let Ok(projects) = desktop::fleet::home_move_projects(home) else {
                    continue;
                };
                if let Err(error) = home.advance_home_move(&moving.id, &projects, now) {
                    orbist_trace::event!("fleet.home_move_step_failed");
                    orbist_trace::err!("home move interrupted: {error}");
                }
            }
        }
    }

    fn refresh(&mut self, home: &mut Coordinator) {
        match self.read(home) {
            Ok(latest) => {
                if *self.views.borrow() == latest || !self.may_publish(home) {
                    return;
                }
                if orbist_trace::enabled()
                    && let Some(cloud) = &latest.cloud
                {
                    trace::cloud(self.views.borrow().cloud.as_deref(), cloud);
                }
                self.views.send_replace(latest);
            }
            Err(error) => {
                orbist_trace::event!("service.view_error");
                orbist_trace::err!("cannot read the view: {error}");
            }
        }
    }

    fn read(&mut self, home: &mut Coordinator) -> Result<LocalView, ReplicaError> {
        orbist_trace::skip!("Read-only view assembly on every service pass");
        let mut latest = view::read_with(home, Some(&mut self.recovery), Some(&self.cloud))?;
        latest.sign_ins = self.sign_ins.views();
        latest.forge_sign_ins = self.forges.views();
        latest.forge = execution::forge_identity(&desktop::Journal(home))?;
        Ok(latest)
    }

    fn capture(&mut self, home: &mut Coordinator) {
        self.captured = Instant::now();
        self.recovery.invalidate_active();
        let millis = view::millis();
        match desktop::capture_runs(home, millis) {
            Ok(failures) => {
                if !failures.is_empty() {
                    orbist_trace::event!("recovery.capture_failed", "count": failures.len());
                }
                for failure in failures {
                    orbist_trace::err!("cannot keep a recoverable copy of {failure}");
                }
            }
            Err(error) => {
                orbist_trace::event!("recovery.capture_error");
                orbist_trace::err!("cannot keep recoverable copies: {error}");
            }
        }
    }

    fn take_quota(&mut self, home: &mut Coordinator, started: Instant, results: Vec<QuotaResult>) {
        orbist_trace::skip!("Applies a finished quota poll recorded by its own events");
        self.quota_refreshing = false;
        if self.quota_polled == Some(started) {
            let connected = quota_targets(home);
            let current = results
                .into_iter()
                .filter(|(harness, id, _)| {
                    connected
                        .iter()
                        .any(|(known, name)| known == harness && id == name)
                })
                .collect();
            apply_quota_results(home, current, view::millis());
        }
    }

    fn defer_fenced_report(&mut self, report: Report) {
        orbist_trace::event!("service.report_fenced");
        match report {
            Report::Authorize(_, answer) => {
                answer.send(Err(Refusal::StaleGeneration)).ok();
            }
            Report::Ask(_, _, answer) => {
                answer.send(false).ok();
            }
            Report::Webhook(_) => {}
            pending => self.deferred.push(pending),
        }
    }

    pub(crate) fn take(&mut self, home: &mut Coordinator, report: Report) {
        if !self.may_publish(home) {
            self.defer_fenced_report(report);
            return;
        }
        let authority = report.authority(home);
        if !matches!(authority, Ok(()) | Err(Refusal::Revoked)) {
            self.deferred.push(report);
            return;
        }
        let recorded = match report {
            Report::Authorize(task, answer) => {
                let result = authority.and_then(|()| authorize_launch(home, &task));
                answer.send(result).ok();
                return;
            }
            #[cfg(target_os = "linux")]
            Report::BeforeSleep(ready) => {
                orbist_trace::event!("recovery.before_sleep");
                self.capture(home);
                ready.send(()).ok();
                return;
            }
            Report::Webhook(delivery) => {
                delivery.settle(home);
                return;
            }
            Report::SignIn => return,
            Report::Quota(started, results) => {
                self.take_quota(home, started, results);
                Ok(())
            }
            Report::Observation(task, event) => desktop::observation(home, &task, &event),
            Report::Session(task, session) => {
                self.recovery.invalidate_active();
                desktop::note_session(home, &task, &session)
            }
            Report::Ask(task, ask, answer) => {
                if authority.is_err() {
                    answer.send(false).ok();
                    return;
                }
                desktop::request_approval(home, &task, &ask).map(|ruled| match ruled {
                    Ruled::Waiting(approval) => {
                        self.waiting.entry(approval.id).or_default().push(Box::new(
                            move |allowed| {
                                answer.send(allowed).ok();
                            },
                        ));
                    }
                    ruled => {
                        answer
                            .send(matches!(ruled, Ruled::Allowed) && self.may_publish(home))
                            .ok();
                    }
                })
            }
            Report::Done(task, stop, outcome, delivery) => {
                if self
                    .stops
                    .get(&task)
                    .is_none_or(|live| !Arc::ptr_eq(live, &stop))
                {
                    return;
                }
                let outcome = authority
                    .map_err(|reason| execution::DriveError::Refused(reason.to_string()))
                    .and(outcome);
                if let (Ok(turn), Some(mut entry)) = (&outcome, delivery) {
                    entry.0.session.clone_from(&turn.session);
                    if execution::record_system1(&mut desktop::Journal(home), &entry.0, &entry.1)
                        .is_err()
                    {
                        orbist_trace::err!("cannot record System 1 usage");
                    }
                }
                self.interrupt_approvals(&task);
                self.stops.remove(&task);
                self.capture(home);
                desktop::settle_run(home, self.setup(), &task, outcome)
                    .and_then(|()| delivery::stage(home, &task))
            }
        };
        if let Err(error) = recorded {
            orbist_trace::event!("service.report_error");
            orbist_trace::err!("cannot record the run: {error}");
        }
    }

    #[cfg(test)]
    pub(crate) fn handle(
        &mut self,
        home: &mut Coordinator,
        request: LocalRequest,
        reply: oneshot::Sender<LocalReply>,
    ) {
        self.handle_as(home, request, reply, &cloud::Caller::owner());
    }

    fn handle_cloud(
        &mut self,
        home: &mut Coordinator,
        request: &LocalRequest,
        caller: &cloud::Caller,
    ) -> LocalReply {
        orbist_trace::skip!("Cloud requests are traced by the cloud runtime that answers them");
        self.batch.begin();
        let mut answered = self.cloud.handle(home, request, &self.data, caller);
        let writes = self.batch.take();
        if !matches!(answered, LocalReply::Refused { .. })
            && !writes.is_empty()
            && home.commit_with(None, &writes).is_err()
        {
            answered = refused(&"Cannot save cloud settings. Retry this operation");
        }
        if !matches!(answered, LocalReply::Refused { .. })
            && matches!(request, LocalRequest::Keyed { .. })
        {
            self.sync_network_door();
            if let LocalRequest::Keyed { request, .. } = request
                && matches!(request.as_ref(), LocalRequest::SetNetworkMode(_))
                && !self.cloud.network_gate.allows_network()
            {
                mark_quota_stale(home);
            }
            self.refresh(home);
        }
        answered
    }

    fn standby_reply(
        &self,
        home: &mut Coordinator,
        request: &LocalRequest,
        caller: &cloud::Caller,
    ) -> Option<LocalReply> {
        orbist_trace::skip!("Takeover is recorded by the coordinator");
        if self.term.is_none() && caller.origin() == "local" {
            let inner = match request {
                LocalRequest::Keyed { request, .. } => request.as_ref(),
                request => request,
            };
            if let LocalRequest::ManualTakeover { confirmed } = inner {
                return Some(done(home.manual_takeover(*confirmed).map(drop)));
            }
        }
        let read_only = matches!(
            request,
            LocalRequest::View | LocalRequest::Watch | LocalRequest::Records { .. }
        );
        (!(self.may_publish(home) || self.term.is_none() && read_only)).then(|| Self::stale(home))
    }

    pub(crate) fn handle_as(
        &mut self,
        home: &mut Coordinator,
        request: LocalRequest,
        reply: oneshot::Sender<LocalReply>,
        caller: &cloud::Caller,
    ) {
        orbist_trace::skip!("Per-request dispatch on the service hot path");
        if let Some(answer) = self.standby_reply(home, &request, caller) {
            reply.send(answer).ok();
            return;
        }
        if steering::is_steer(&request) && !crate::remote::can_steer(home, caller) {
            reply.send(refused(&Refusal::Revoked)).ok();
            return;
        }
        if request == LocalRequest::Watch && self.term.is_some_and(|term| term > 0) {
            reply
                .send(LocalReply::View(Box::new(self.views.borrow().clone())))
                .ok();
            return;
        }
        if request.is_cloud()
            || matches!(&request,LocalRequest::Keyed{request,..} if request.is_cloud())
        {
            let answered = self.handle_cloud(home, &request, caller);
            self.publish_reply(home, reply, answered);
            return;
        }
        let answered = match request {
            LocalRequest::StartAccountSignIn { provider, device } => {
                self.start_account_login(home, &provider, device, &caller.name)
            }
            LocalRequest::Browser { task, action } => {
                if self
                    .views
                    .borrow()
                    .mates
                    .iter()
                    .any(|mate| mate.crew.iter().any(|crew| crew.task == task))
                {
                    self.browsers.handle(home, &self.data, task, action)
                } else {
                    refused(&"Unknown browser task")
                }
            }
            LocalRequest::SteerRun { .. } => refused(&"Steering needs a delivery key"),
            LocalRequest::System1Hook { event } if event.harness == "mcp" => self
                .proxies
                .handle(home, &self.actions, &self.data, &event)
                .unwrap_or_else(|| refused(&"MCP launch unavailable")),
            LocalRequest::System1Hook { event } => self.deliveries.hook_with(
                home,
                &self.data,
                &event,
                self.cloud.network_gate.allows_network(),
            ),
            LocalRequest::RequerySystem1 {
                handle,
                offset,
                limit,
            } => crate::system1::requery(home, &self.data, &handle, offset, limit),
            LocalRequest::Tool {
                agent,
                name,
                arguments,
            } => match home
                .check_caller(&agent)
                .map_err(|e| e.to_string())
                .and_then(|()| tools::offered(home, &agent))
            {
                Ok(offered) if !offered.contains(&name) => {
                    refused(&format!("{name} is not offered to {agent}"))
                }
                Ok(_) if name == "system1_requery" => {
                    crate::system1::tool(home, &self.data, &agent, arguments)
                }
                Ok(_) if name == tools::APPROVAL => {
                    return self.request(home, &agent, &arguments, reply);
                }
                Ok(_) if !self.may_publish(home) => refused(&Refusal::StaleGeneration),
                Ok(_) => tools::act(home, &agent, &name, arguments)
                    .map_or_else(|error| refused(&error), LocalReply::Output),
                Err(error) => refused(&error),
            },
            request @ (LocalRequest::Answer { .. } | LocalRequest::Retry { .. }) => {
                let (reply, changes) = self.staged_answer(home, request, None);
                if reply == LocalReply::Done {
                    done(home.commit_with(None, &changes))
                } else {
                    reply
                }
            }
            request => self.answer(home, request),
        };
        self.advance(home);
        self.publish_reply(home, reply, answered);
    }

    fn request(
        &mut self,
        home: &mut Coordinator,
        agent: &str,
        arguments: &Value,
        reply: oneshot::Sender<LocalReply>,
    ) {
        orbist_trace::skip!(
            "Approval requests are traced by desktop::request_approval and may contain private summaries"
        );
        let decided = |allowed: bool| LocalReply::Output(json!({ "allowed": allowed }));
        let Some(summary) = arguments["summary"].as_str() else {
            reply.send(refused(&"summary is missing")).ok();
            return;
        };
        let ask = Ask {
            tool: tools::APPROVAL.to_owned(),
            detail: summary.to_owned(),
        };
        match desktop::request_approval(home, agent, &ask) {
            Ok(Ruled::Waiting(approval)) => {
                self.waiting
                    .entry(approval.id)
                    .or_default()
                    .push(Box::new(move |allowed| {
                        reply.send(decided(allowed)).ok();
                    }));
                self.advance(home);
            }
            Ok(ruled) => {
                reply
                    .send(decided(
                        matches!(ruled, Ruled::Allowed) && self.may_publish(home),
                    ))
                    .ok();
            }
            Err(error) => {
                reply.send(refused(&error)).ok();
            }
        }
    }

    pub(crate) fn once(
        &mut self,
        home: &mut Coordinator,
        key: &str,
        request: LocalRequest,
        caller: Option<&phone::Phone>,
    ) -> LocalReply {
        orbist_trace::skip!("Single service pass that delegates to traced handlers");
        if matches!(
            request,
            LocalRequest::Keyed { .. }
                | LocalRequest::Browser { .. }
                | LocalRequest::StoreCredential { .. }
                | LocalRequest::PiKey { .. }
                | LocalRequest::CustomEndpoint { .. }
                | LocalRequest::CheckSecret { .. }
                | LocalRequest::DecideDesktop { .. }
                | LocalRequest::System1Hook { .. }
                | LocalRequest::RequerySystem1 { .. }
                | LocalRequest::AllowDesktop { .. }
                | LocalRequest::ForgetDesktop { .. }
                | LocalRequest::StartFreeze { .. }
                | LocalRequest::StopFreeze
                | LocalRequest::ExportCorpus { .. }
        ) {
            return refused(&"this request must be sent directly");
        }
        if let LocalRequest::SteerRun {
            task,
            target,
            message,
        } = &request
        {
            return steering::deliver(home, &self.batch, key, task, target, message);
        }
        let digest = if caller.is_some() {
            let Ok(encoded) = serde_json::to_vec(&request) else {
                return refused(&"the request could not be encoded");
            };
            Some(base64::Engine::encode(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                <sha2::Sha256 as sha2::Digest>::digest(&encoded),
            ))
        } else {
            None
        };
        let key = format!("keyed/{key}");
        let mut applied: Vec<Record> = match home.records(Scope::Engine) {
            Ok(records) => records
                .into_iter()
                .filter(|record| record.key.starts_with("keyed/"))
                .collect(),
            Err(error) => return refused(&error),
        };
        if let Some(existing) = applied.iter().find(|record| record.key == key) {
            let Some(digest) = digest.as_deref() else {
                return LocalReply::Done;
            };
            return match existing.value.as_str() {
                Some(held) if held == digest => LocalReply::Done,
                None if existing.value.is_null() => match request {
                    LocalRequest::Submit(Command::Ask {
                        request: ref req_id,
                        ..
                    }) if matches!(work::receipt_exists(home, PRINCIPAL, req_id), Ok(true)) => {
                        self.answer(home, request)
                    }
                    _ => refused(&"this key already names another request"),
                },
                Some(_) | None => refused(&"this key already names another request"),
            };
        }
        let (reply, mut changes) = self.staged_answer(home, request, caller);
        crash_point();
        if !matches!(reply, LocalReply::Refused { .. }) {
            applied.sort_by_key(|record| record.updated_at);
            let next = applied.last().map_or(0, |record| record.updated_at + 1);
            let stale = (applied.len() + 1).saturating_sub(KEPT_KEYS);
            changes.extend(
                applied
                    .into_iter()
                    .take(stale)
                    .map(|record| Change::Delete {
                        scope: Scope::Engine,
                        key: record.key,
                    }),
            );
            changes.push(Change::Put(Record {
                scope: Scope::Engine,
                key,
                updated_at: next,
                value: digest.map_or(Value::Null, Value::String),
            }));
        }
        match home.commit_with(None, &changes) {
            Ok(()) => reply,
            Err(refusal) => refused(&format!("the change could not be saved: {refusal:?}")),
        }
    }

    fn staged_answer(
        &mut self,
        home: &mut Coordinator,
        request: LocalRequest,
        caller: Option<&phone::Phone>,
    ) -> (LocalReply, Vec<Change>) {
        orbist_trace::skip!("Carries staged answer text, which must stay out of the trace");
        let resumed = match &request {
            LocalRequest::Retry { task } => Some(task.clone()),
            LocalRequest::Answer { task, .. } if caller.is_none() => Some(task.clone()),
            _ => None,
        };
        self.batch.begin();
        let reply = self.answer(home, request);
        let mut changes = self.batch.take();
        let task = match (&reply, resumed.as_ref()) {
            (LocalReply::Accepted { task }, _) if caller.is_some() => task,
            (LocalReply::Done, Some(task)) => task,
            _ => return (reply, changes),
        };
        let key = Coordinator::caller_key(task);
        if let Some(phone) = caller {
            match home.lookup(Scope::Engine, &key) {
                Ok(Some(_)) => return (reply, changes),
                Err(error) => return (refused(&error), Vec::new()),
                Ok(None) => {}
            }
            changes.push(Change::Put(Record {
                scope: Scope::Engine,
                key,
                updated_at: 0,
                value: json!({"pin":phone.pin, "grant":phone.grant, "node":phone.node}),
            }));
        } else {
            changes.push(Change::Delete {
                scope: Scope::Engine,
                key,
            });
        }
        (reply, changes)
    }

    fn start_account_login(
        &mut self,
        home: &mut Coordinator,
        provider: &str,
        device: bool,
        owner: &str,
    ) -> LocalReply {
        orbist_trace::skip!("SignIns records the start without caller identity or credentials");
        if !self.cloud.network_gate.allows_network() {
            orbist_trace::event!(
                "network.blocked",
                "surface": "sign_in",
                "mode": "offline"
            );
            return refused(&"Network access is disabled in offline mode");
        }
        let wake = self.sign_in_wake();
        self.sign_ins
            .start(
                home,
                &self.data,
                &self.programs,
                provider,
                (device, owner),
                wake,
            )
            .map_or_else(
                |error| refused(&error),
                |session| LocalReply::Output(json!({ "session": session })),
            )
    }

    fn sign_in_wake(&self) -> crate::account_sign_in::Wake {
        orbist_trace::skip!("The service records sign-in results when handling reports");
        let reports = self.reports.clone();
        Arc::new(move || {
            reports.send(Report::SignIn).ok();
        })
    }

    #[allow(clippy::too_many_lines)]
    fn answer(&mut self, home: &mut Coordinator, request: LocalRequest) -> LocalReply {
        orbist_trace::skip!("Carries the user's answer text, which must stay out of the trace");
        match request {
            LocalRequest::Tools { agent } => {
                tools::offered(home, &agent).map_or_else(|error| refused(&error), LocalReply::Tools)
            }
            LocalRequest::Tool { name, .. } => refused(&format!("{name} was not routed")),
            LocalRequest::Submit(command) => submit(home, &command),
            LocalRequest::Keyed { key, request } => self.once(home, &key, *request, None),
            LocalRequest::Select { target } => done(work::select(home, PRINCIPAL, target)),
            LocalRequest::Answer {
                task,
                question,
                answer,
            } => done(desktop::answer(home, &task, &question, &answer)),
            LocalRequest::Decide {
                card,
                update,
                answer,
            } => decide_card(home, &card, &update, &answer),
            LocalRequest::Approve {
                approval,
                allow,
                lifetime,
            } => self.approve(home, &approval, allow, lifetime),
            LocalRequest::ReadPermissions => desktop::permissions(home)
                .and_then(|view| Ok(serde_json::to_value(view)?))
                .map_or_else(|e| refused(&e), LocalReply::Output),
            LocalRequest::RevokeAlways { id } => done(desktop::revoke_grant(home, &id)),
            LocalRequest::RestoreCheckpoint { task, at } => done(desktop::restore_checkpoint(
                home, &self.data, &task, at, false,
            )),
            LocalRequest::RewindConversation { task, at } => done(desktop::restore_checkpoint(
                home, &self.data, &task, at, true,
            )),
            LocalRequest::ReconcileEffect { task, effect } => done(execution::reconcile_action(
                &mut desktop::Journal(home),
                &self.programs,
                &task,
                &effect,
            )),
            LocalRequest::ApproveAlways { approval } => self.approve(
                home,
                &approval,
                true,
                orbist_protocol::local::ApprovalLifetime::AlwaysV1,
            ),
            LocalRequest::PinNote { note } => done(desktop::pin_note(home, &note)),
            LocalRequest::UnpinNote { id } => done(desktop::unpin_note(home, &id)),
            LocalRequest::Retry { task } => retry(home, &task),
            LocalRequest::Stop { task } => self.stop(home, &task),
            LocalRequest::Steer { task, message } => steer(home, &task, &message),
            request => self.answer_device(home, request),
        }
    }

    fn answer_device(&mut self, home: &mut Coordinator, request: LocalRequest) -> LocalReply {
        orbist_trace::skip!(
            "The request trace already records device operations without sign-in data"
        );
        match request {
            LocalRequest::DecideDesktop { request, allow } => match &self.desktops {
                Some(desktops) => done(desktops.decide(home, &request, allow)),
                None => refused(&"the listener for other computers is off"),
            },
            LocalRequest::RequestDesktop { fingerprint, role } => match &self.desktops {
                Some(desktops) => desktops.request(home, fingerprint, role).map_or_else(
                    |error| refused(&error),
                    |link| LocalReply::Output(json!({ "link": link })),
                ),
                None => refused(&"the listener for other computers is off"),
            },
            LocalRequest::AllowDesktop { fingerprint, role } => match &self.desktops {
                Some(desktops) => desktops.allow(home, &fingerprint, role).map_or_else(
                    |error| refused(&error),
                    |link| LocalReply::Output(json!({ "link": link })),
                ),
                None => refused(&"the listener for other computers is off"),
            },
            LocalRequest::ForgetDesktop { fingerprint } => match &self.desktops {
                Some(desktops) => done(desktops.forget(home, &fingerprint)),
                None => done(crate::remote::forget_saved(home, &fingerprint)),
            },
            LocalRequest::InvitePhone => match &self.door {
                Some(door) => phone::invite(home, door).map_or_else(
                    |error| refused(&error),
                    |(link, expires)| {
                        LocalReply::Output(json!({ "link": link, "expires": expires }))
                    },
                ),
                None => refused(&"the phone listener is off"),
            },
            LocalRequest::RevokeInvites => done(phone::revoke_invites(home)),
            LocalRequest::RemovePhone { device } => done(phone::remove(home, &device)),
            LocalRequest::ChooseLogin { agent, mode } => {
                done(desktop::choose_login(home, self.setup(), &agent, &mode))
            }
            LocalRequest::RefreshQuota => self.refresh_quota(home),
            LocalRequest::StartAccountSignIn { provider, device } => {
                self.start_account_login(home, &provider, device, "owner")
            }
            LocalRequest::AccountSignInCode { session, code } => {
                done(self.sign_ins.code(&session, &code))
            }
            LocalRequest::CancelAccountSignIn { session } => done(self.sign_ins.cancel(&session)),
            LocalRequest::StartForgeSignIn { forge, existing } => {
                self.start_forge_sign_in(home, &forge, existing)
            }
            LocalRequest::CancelForgeSignIn { session } => done(self.forges.cancel(&session)),
            LocalRequest::Deliver {
                task,
                update,
                action,
            } => done(delivery::answer(home, &TaskId(task), &update, &action)),
            LocalRequest::DisconnectForge { forge } => {
                done(
                    self.forges
                        .disconnect(home, &self.data, &self.programs, &forge),
                )
            }
            LocalRequest::StartFreeze { .. }
            | LocalRequest::StopFreeze
            | LocalRequest::ExportCorpus { .. } => self.developer_diagnostic(home, request),
            LocalRequest::View | LocalRequest::Watch => self.read(home).map_or_else(
                |error| refused(&error),
                |view| LocalReply::View(Box::new(view)),
            ),
            LocalRequest::ShutdownIfIdle { .. } => refused(&if crate::peers::desktop_started() {
                orbist_protocol::local::RESTART_DEFERRED
            } else {
                orbist_protocol::local::NOT_DESKTOP_STARTED
            }),
            request => settings::answer(home, &self.data, request),
        }
    }

    fn start_forge_sign_in(
        &mut self,
        home: &mut Coordinator,
        forge: &str,
        existing: bool,
    ) -> LocalReply {
        if self.cloud.network_gate.allows_network() {
            orbist_trace::skip!("Forge sign-in start is permitted under current NetworkMode");
            let wake = self.sign_in_wake();
            self.forges
                .start(home, &self.data, &self.programs, forge, existing, wake)
                .map_or_else(
                    |error| refused(&error),
                    |session| LocalReply::Output(json!({ "session": session })),
                )
        } else {
            orbist_trace::event!(
                "network.blocked",
                "surface": "sign_in",
                "mode": "offline"
            );
            refused(&"Network access is disabled in offline mode")
        }
    }

    fn developer_diagnostic(
        &mut self,
        home: &mut Coordinator,
        request: LocalRequest,
    ) -> LocalReply {
        if !self.developer {
            let operation = match &request {
                LocalRequest::StartFreeze { .. } => "start_freeze",
                LocalRequest::StopFreeze => "stop_freeze",
                LocalRequest::ExportCorpus { .. } => "export_corpus",
                _ => "unknown",
            };
            orbist_trace::event!("diagnostics.refused", "operation": operation);
            return refused(&"developer tools are only available in development and alpha builds");
        }
        match request {
            LocalRequest::StartFreeze {
                threshold_ms,
                limit,
            } => {
                let limit = limit.clamp(1, 1024);
                let threshold_ms = threshold_ms.max(1);
                let mut recorder =
                    orbist_engine::diagnostics::FreezeRecorder::new(limit, threshold_ms);
                recorder.heartbeat(now_millis());
                self.freeze = Some(recorder);
                orbist_trace::event!(
                    "diagnostics.freeze_started",
                    "threshold_ms": threshold_ms,
                    "limit": limit
                );
                LocalReply::Done
            }
            LocalRequest::StopFreeze => {
                let (stalls, dropped) = match self.freeze.take() {
                    Some(mut recorder) => {
                        recorder.heartbeat(now_millis());
                        (recorder.stalls().to_vec(), recorder.dropped())
                    }
                    None => (Vec::new(), 0),
                };
                orbist_trace::event!(
                    "diagnostics.freeze_stopped",
                    "stalls": stalls.len(),
                    "dropped": dropped
                );
                LocalReply::FreezeStopped { stalls, dropped }
            }
            LocalRequest::ExportCorpus { path } => match export_corpus(home, Path::new(&path)) {
                Ok(events) => LocalReply::CorpusExported { path, events },
                Err(reason) => refused(&reason),
            },
            _ => refused(&"unsupported developer diagnostic request"),
        }
    }

    fn interrupt_approvals(&mut self, task: &str) {
        let prefix = format!("{task}/");
        let pending = self.waiting.len();
        self.waiting.retain(|id, _| !id.starts_with(&prefix));
        if self.waiting.len() < pending {
            orbist_trace::event!("approval.interrupted", "task": task);
        }
    }

    fn confirm_stop(&mut self, task: &str, started: u64, at: u64) -> bool {
        orbist_trace::skip!(
            "The enclosing stop request records the task, never the checkpoint path"
        );
        let evidence = (task.to_owned(), started, at);
        if self.stop_confirmation.as_ref() == Some(&evidence) {
            self.stop_confirmation = None;
            true
        } else {
            self.stop_confirmation = Some(evidence);
            false
        }
    }

    fn stop(&mut self, home: &mut Coordinator, task: &str) -> LocalReply {
        let runs = match desktop::runs(home) {
            Ok(runs) => runs,
            Err(error) => return refused(&error),
        };
        let Some(run) = runs.iter().find(|r| r.task == task) else {
            return refused(&"nothing is running");
        };
        orbist_trace::event!("run.stop_requested","task":task,"state":run.state);
        if matches!(
            run.state,
            RunState::Waiting | RunState::WaitingOnUser | RunState::Working
        ) {
            let checkpoint = match desktop::checkpoint_result(home, run) {
                Ok(summary) => summary,
                Err(error) => return refused(&error),
            };
            if let Some(at) = checkpoint
                && !self.confirm_stop(task, run.started, at)
            {
                return refused(&format!(
                    "Stop {task} again to confirm discarding work from checkpoint {at} in {}",
                    run.directory.display()
                ));
            }
        }
        match run.state {
            RunState::Working => match self.stops.get(task) {
                Some(stop) => {
                    if let Err(error) = execution::request_stop(&mut desktop::Journal(home), task) {
                        return refused(&error);
                    }
                    stop.store(true, Ordering::SeqCst);
                    self.interrupt_approvals(task);
                    LocalReply::Done
                }
                None => refused(&"nothing is running"),
            },
            RunState::Waiting | RunState::WaitingOnUser => done(desktop::settle_run(
                home,
                self.setup(),
                task,
                Err(STOPPED.to_owned().into()),
            )),
            _ => refused(&"nothing is running"),
        }
    }

    fn approve(
        &mut self,
        home: &mut Coordinator,
        id: &str,
        allow: bool,
        lifetime: orbist_protocol::local::ApprovalLifetime,
    ) -> LocalReply {
        orbist_trace::event!("approval.local_decision", "approval_id": id, "allow": allow);
        let found = desktop::pending_approvals(home)
            .map(|pending| pending.into_iter().find(|approval| approval.id == id));
        let approval = match found {
            Ok(Some(approval)) => approval,
            Ok(None) => return refused(&"nothing waits on this approval"),
            Err(error) => return refused(&error),
        };
        let allow = match home.check_caller(&approval.task) {
            Ok(()) => allow,
            Err(Refusal::Revoked) => false,
            Err(error) => return refused(&error),
        };
        if allow
            && lifetime == orbist_protocol::local::ApprovalLifetime::AlwaysV1
            && !approval.current(home)
        {
            return refused(&"Command revision or scope changed. Review the new request.");
        }
        match self.waiting.remove(id) {
            Some(waiters) => done(
                desktop::decide(home, &approval, allow, lifetime, false).map(|allowed| {
                    for waiter in waiters {
                        waiter(allowed && self.may_publish(home));
                    }
                }),
            ),
            None => done(desktop::decide(home, &approval, allow, lifetime, true).map(drop)),
        }
    }
}

fn authorize_spawn(home: &mut Coordinator, task: &str) -> Result<(), Refusal> {
    orbist_trace::skip!("Recheck project scope just before launch without exposing the login");
    let run = desktop::runs(home)
        .map_err(|_| Refusal::Revoked)?
        .into_iter()
        .find(|r| r.task == task)
        .ok_or(Refusal::Revoked)?;
    execution::in_scope(&desktop::Journal(home), &run.account, task)
        .unwrap_or(false)
        .then_some(())
        .ok_or(Refusal::Revoked)
}

fn adopt_selection(home: &mut Coordinator) -> Result<(), String> {
    let failed = |error: ReplicaError| error.to_string();
    if work::selected(home, PRINCIPAL).map_err(failed)?.is_some() {
        return Ok(());
    }
    match work::selected(home, EARLIER_PRINCIPAL).map_err(failed)? {
        Some(target) => {
            work::select(home, PRINCIPAL, target).map_err(|refusal| format!("{refusal:?}"))
        }
        None => Ok(()),
    }
}

fn submit(home: &mut Coordinator, command: &Command) -> LocalReply {
    orbist_trace::skip!("Service::handle_as traces submit requests through service.request");
    let receipt = match work::submit_at(home, PRINCIPAL, command, Some(crate::view::millis())) {
        Ok(Some(receipt)) => receipt,
        Ok(None) => return LocalReply::Done,
        Err(error) => return refused(&error),
    };
    let task = receipt.task.0;
    let queued = desktop::runs(home).and_then(|runs| {
        if runs.iter().any(|run| run.task == task) {
            Ok(())
        } else {
            desktop::queue_run(home, &task)
        }
    });
    queued.map_or_else(|error| refused(&error), |()| LocalReply::Accepted { task })
}

fn decide_card(home: &mut Coordinator, card: &str, update: &str, answer: &str) -> LocalReply {
    orbist_trace::skip!("Carries the user's card answer, which must stay out of the trace");
    if let Some((project, setting)) = card
        .strip_prefix("drift/")
        .and_then(|rest| rest.split_once('/'))
        && let Ok(id) = project.parse::<u64>()
    {
        work::clear_drift(home, orbist_domain::projects::ProjectId(id), setting).ok();
    }
    done(desktop::record_decision(home, card, update, answer))
}

fn steer(home: &mut Coordinator, task: &str, message: &str) -> LocalReply {
    orbist_trace::event!("service.steer", "task": task);
    let captain = home.identity().clone();
    let task_id = TaskId(task.to_owned());
    match work::generation(home, &task_id) {
        Ok(generation) => {
            let res = work::steer(home, &captain, &task_id, generation, message);
            if res.is_ok()
                && let Ok(Some(found)) = desktop::task_of(home, task)
                && let orbist_domain::projects::NavigationTarget::Project(project) = found.target
            {
                work::note_correction(home, project, message, task).ok();
            }
            done(res)
        }
        Err(error) => refused(&error),
    }
}

fn retry(home: &mut Coordinator, task: &str) -> LocalReply {
    let held = desktop::runs(home).map(|runs| {
        runs.into_iter()
            .find(|run| run.task == task)
            .map(|run| run.state)
    });
    match held {
        Ok(Some(RunState::Done | RunState::Failed)) => done(desktop::queue_run(home, task)),
        Ok(_) => refused(&"this task has no finished run to retry"),
        Err(error) => refused(&error),
    }
}

fn mark_quota_stale(home: &mut Coordinator) {
    let mut marked = 0usize;
    for (_, account) in quota_targets(home) {
        if let Err(error) = execution::mark_stale(&mut desktop::Journal(home), &account) {
            orbist_trace::err!("cannot mark quota stale: {error}");
        } else {
            marked += 1;
        }
    }
    if marked > 0 {
        orbist_trace::event!("quota.marked_stale", "accounts": marked);
    } else {
        orbist_trace::skip!("No connected accounts to mark stale");
    }
}

fn quota_targets(home: &mut Coordinator) -> Vec<(execution::Harness, String)> {
    orbist_trace::skip!("Read-only enumeration of connected accounts for quota polling");
    let mut targets = Vec::new();
    if let Ok(accounts) = desktop::accounts(home) {
        for account in accounts {
            if !account.paused
                && matches!(
                    account.sign_in.harness,
                    execution::Harness::Claude
                        | execution::Harness::Codex
                        | execution::Harness::Antigravity
                )
            {
                targets.push((account.sign_in.harness, account.sign_in.identity));
            }
        }
    }
    for (harness, identity) in desktop::system_logins(home) {
        if matches!(
            harness,
            execution::Harness::Claude | execution::Harness::Codex
        ) && !targets
            .iter()
            .any(|(known, name)| *known == harness && *name == identity)
        {
            targets.push((harness, identity));
        }
    }
    targets
}

fn sync_window(
    home: &mut Coordinator,
    harness: execution::Harness,
    account: &str,
    now: u64,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Pool mirror of the accepted quota reading");
    let mut journal = desktop::Journal(home);
    let reading = execution::standing(&journal, account, now)?;
    if let execution::Allowance::Fresh(left) = reading.allowance {
        let provider = format!("{harness:?}").to_lowercase();
        execution::record_window(
            &mut journal,
            account,
            &provider,
            execution::Window {
                name: "provider".into(),
                observed_at: reading.read_at,
                remaining: u32::try_from(left).unwrap_or(u32::MAX),
                resets_at: reading.resets_at.map_or(u64::MAX, |ms| ms.div_ceil(1000)),
            },
            now / 1000,
        )?;
    }
    Ok(())
}

fn apply_quota_results(home: &mut Coordinator, results: Vec<QuotaResult>, now: u64) {
    orbist_trace::skip!("apply_reading and refresh_models record each account transition");
    for (harness, account, outcome) in results {
        match outcome {
            Ok(snapshot) => {
                if let Err(error) = execution::apply_reading(
                    &mut desktop::Journal(home),
                    &account,
                    Ok(snapshot.reading),
                    now,
                ) {
                    orbist_trace::err!("cannot record quota reading: {error}");
                } else if let Err(error) = sync_window(home, harness, &account, now) {
                    orbist_trace::err!("cannot record quota window: {error}");
                }
                if !snapshot.models.is_empty()
                    && let Err(error) = execution::refresh_models(
                        &mut desktop::Journal(home),
                        harness,
                        &snapshot.models,
                    )
                {
                    orbist_trace::err!("cannot record model listing: {error}");
                }
            }
            Err(reason) => {
                if let Err(error) = execution::apply_reading(
                    &mut desktop::Journal(home),
                    &account,
                    Err(&reason),
                    now,
                ) {
                    orbist_trace::err!("cannot record quota failure: {error}");
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{net::SocketAddr, panic::AssertUnwindSafe, path::Path};

    use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
    use orbist_store::Store;

    use super::*;
    use crate::staged::Staged;

    pub(crate) fn open(folder: &Path) -> (Coordinator, Service) {
        open_with(folder, cloud::Runtime::default())
    }

    pub(super) fn open_with(folder: &Path, runtime: cloud::Runtime) -> (Coordinator, Service) {
        open_using(folder, runtime, Programs::none())
    }

    pub(crate) fn open_using(
        folder: &Path,
        runtime: cloud::Runtime,
        programs: Programs,
    ) -> (Coordinator, Service) {
        let identity = PeerIdentity {
            node_key: NodeKey("local".to_owned()),
            tailnet_id: TailnetId("local".to_owned()),
            device_name: "desk".to_owned(),
        };
        let store = Staged::new(Store::open(&folder.join("orbist.redb")).unwrap());
        let batch = store.batch();
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        let mut home = Coordinator::restore(identity, address, store).unwrap();
        let actions = ToolServer {
            program: "true".to_owned(),
            arguments: Vec::new(),
        };
        let (service, _) = Service::start(
            &mut home,
            folder.to_owned(),
            programs,
            actions,
            batch,
            runtime,
        )
        .unwrap();
        (home, service)
    }

    #[test]
    fn stop_must_confirm_same_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let (_home, mut service) = open(dir.path());
        assert!(!service.confirm_stop("t1", 1, 10));
        assert!(!service.confirm_stop("t1", 1, 20));
        assert!(service.confirm_stop("t1", 1, 20));
        assert!(!service.confirm_stop("t1", 1, 20));
    }
    fn keyed(key: &str, request: LocalRequest) -> LocalRequest {
        LocalRequest::Keyed {
            key: key.to_owned(),
            request: Box::new(request),
        }
    }

    fn call_as(
        home: &mut Coordinator,
        service: &mut Service,
        request: LocalRequest,
        caller: &phone::Phone,
    ) -> LocalReply {
        let LocalRequest::Keyed { key, request } = request else {
            panic!("expected keyed phone request");
        };
        service.once(home, &key, *request, Some(caller))
    }

    pub(crate) fn call(
        home: &mut Coordinator,
        service: &mut Service,
        request: LocalRequest,
    ) -> LocalReply {
        let (reply, mut answered) = oneshot::channel();
        service.handle(home, request, reply);
        answered.try_recv().unwrap()
    }

    fn count(home: &Coordinator, prefix: &str) -> usize {
        let records = home.records(Scope::Engine).unwrap();
        records
            .iter()
            .filter(|record| record.key.starts_with(prefix))
            .count()
    }

    #[test]
    fn a_crash_while_noting_a_write_never_applies_it_twice() {
        let folder = tempfile::tempdir().unwrap();
        let notes = folder.path().join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        let add = keyed(
            "first",
            LocalRequest::AddProject {
                folder: notes.to_string_lossy().into_owned(),
                goal: "Keep notes".to_owned(),
            },
        );
        let (mut home, mut service) = open(folder.path());
        CRASH.set(true);
        let crashed = std::panic::catch_unwind(AssertUnwindSafe(|| {
            call(&mut home, &mut service, add.clone())
        }));
        CRASH.set(false);
        assert!(crashed.is_err());
        drop((home, service));

        let (mut home, mut service) = open(folder.path());
        assert_eq!(count(&home, "project/"), 0);
        for _ in 0..2 {
            assert_eq!(call(&mut home, &mut service, add.clone()), LocalReply::Done);
        }
        assert_eq!(count(&home, "project/"), 1);
    }

    #[test]
    fn only_the_latest_applied_keys_are_kept() {
        let folder = tempfile::tempdir().unwrap();
        let (mut home, mut service) = open(folder.path());
        let secret = |number: usize| {
            keyed(
                &format!("key-{number}"),
                LocalRequest::SaveSecret {
                    name: "DEPLOY_KEY".to_owned(),
                    use_note: number.to_string(),
                },
            )
        };
        for number in 0..KEPT_KEYS + 3 {
            assert_eq!(
                call(&mut home, &mut service, secret(number)),
                LocalReply::Done
            );
        }
        let records = home.records(Scope::Engine).unwrap();
        let kept = |number: usize| {
            records
                .iter()
                .any(|record| record.key == format!("keyed/key-{number}"))
        };
        assert_eq!(count(&home, "keyed/"), KEPT_KEYS);
        assert!(!kept(2));
        assert!(kept(3) && kept(KEPT_KEYS + 2));
    }

    #[test]
    fn phone_null_keyed_record_refuses_different_request_and_eviction_keeps_receipt() {
        let folder = tempfile::tempdir().unwrap();
        let (mut home, mut service) = open(folder.path());
        let phone = phone::Phone {
            pin: "pair1".into(),
            grant: "grant".into(),
            name: "phone".into(),
            system: orbist_protocol::PhoneSystem::Android,
            node: None,
            push: None,
            approve_identity: false,
        };
        home.commit_with(
            None,
            &[Change::Put(Record {
                scope: Scope::Engine,
                key: "keyed/legacy-null".to_owned(),
                updated_at: 1,
                value: Value::Null,
            })],
        )
        .unwrap();

        let stop = keyed(
            "legacy-null",
            LocalRequest::Stop {
                task: "t1".to_owned(),
            },
        );
        assert!(matches!(
            call_as(&mut home, &mut service, stop, &phone),
            LocalReply::Refused { .. }
        ));

        let unreceipted = keyed(
            "legacy-null",
            LocalRequest::Submit(Command::Ask {
                request: orbist_protocol::RequestId("missing-receipt".to_owned()),
                target: orbist_domain::projects::NavigationTarget::Global,
                capture: orbist_protocol::Capture::Typed("should fail".to_owned()),
            }),
        );
        assert!(matches!(
            call_as(&mut home, &mut service, unreceipted, &phone),
            LocalReply::Refused { .. }
        ));

        let ask_cmd = Command::Ask {
            request: orbist_protocol::RequestId("phone-pair1-ask1".to_owned()),
            target: orbist_domain::projects::NavigationTarget::Global,
            capture: orbist_protocol::Capture::Typed("durable ask".to_owned()),
        };
        let first = call_as(
            &mut home,
            &mut service,
            keyed("pair1-ask1", LocalRequest::Submit(ask_cmd.clone())),
            &phone,
        );
        let LocalReply::Accepted { task } = first else {
            panic!("expected Accepted, got {first:?}");
        };

        for number in 0..KEPT_KEYS + 5 {
            assert_eq!(
                call(
                    &mut home,
                    &mut service,
                    keyed(
                        &format!("evict-{number}"),
                        LocalRequest::SaveSecret {
                            name: "K".to_owned(),
                            use_note: number.to_string(),
                        },
                    ),
                ),
                LocalReply::Done
            );
        }

        let replay = call_as(
            &mut home,
            &mut service,
            keyed("pair1-ask1", LocalRequest::Submit(ask_cmd)),
            &phone,
        );
        assert_eq!(replay, LocalReply::Accepted { task });

        let changed = call_as(
            &mut home,
            &mut service,
            keyed(
                "pair1-ask1",
                LocalRequest::Submit(Command::Ask {
                    request: orbist_protocol::RequestId("phone-pair1-ask1".to_owned()),
                    target: orbist_domain::projects::NavigationTarget::Global,
                    capture: orbist_protocol::Capture::Typed("changed ask".to_owned()),
                }),
            ),
            &phone,
        );
        assert!(matches!(changed, LocalReply::Refused { .. }));
    }

    #[test]
    fn media_provider_roundtrip_records_usage_and_refuses_after_withdrawal() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;

        let folder = tempfile::tempdir().unwrap();
        let (mut home, mut service) = open(folder.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let secret = "sk-headless-media-9";
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new((&mut stream).take(4096));
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut headers).unwrap() > 0);
            }
            assert!(headers.contains(&format!("Bearer {secret}")));
            let length = headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .expect("media request content length")
                .1
                .trim()
                .parse::<usize>()
                .unwrap();
            assert!(length <= 4096);
            let mut payload = vec![0; length];
            reader.read_exact(&mut payload).unwrap();
            let request: Value = serde_json::from_slice(&payload).unwrap();
            assert_eq!(request["effect"], "search-effect-1");
            assert_eq!(request["prompt"], "orbist");
            let body = format!("{{\"answer\":\"found {secret}\"}}");
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).unwrap();
        });

        assert_eq!(
            call(
                &mut home,
                &mut service,
                LocalRequest::ConfigureMediaProvider {
                    kind: orbist_protocol::MediaKind::Search,
                    name: "brave".into(),
                    model: String::new(),
                    endpoint: format!("http://{address}/search"),
                    api_key: Some(secret.into()),
                },
            ),
            LocalReply::Done
        );

        let reply = call(
            &mut home,
            &mut service,
            LocalRequest::InvokeMediaProvider {
                kind: orbist_protocol::MediaKind::Search,
                effect: "search-effect-1".into(),
                prompt: "orbist".into(),
            },
        );
        let LocalReply::Output(value) = reply else {
            panic!("expected Output, got {reply:?}");
        };
        let output = value["output"].as_str().unwrap();
        assert!(!output.contains(secret), "{output}");
        assert!(output.contains("[masked]"), "{output}");
        server.join().unwrap();

        let spends = desktop::spends(&home).unwrap();
        assert!(spends.iter().any(|spend| spend.account == "brave"));

        assert_eq!(
            call(
                &mut home,
                &mut service,
                LocalRequest::WithdrawMediaProvider {
                    kind: orbist_protocol::MediaKind::Search,
                },
            ),
            LocalReply::Done
        );
        let refused = call(
            &mut home,
            &mut service,
            LocalRequest::InvokeMediaProvider {
                kind: orbist_protocol::MediaKind::Search,
                effect: "search-effect-2".into(),
                prompt: "orbist".into(),
            },
        );
        assert!(matches!(refused, LocalReply::Refused { .. }));
        assert!(!format!("{refused:?}").contains(secret));
    }

    #[test]
    fn generic_keyed_requests_preserve_null_record_and_avoid_secret_digests() {
        let folder = tempfile::tempdir().unwrap();
        let (mut home, mut service) = open(folder.path());
        home.commit_with(
            None,
            &[Change::Put(Record {
                scope: Scope::Engine,
                key: "keyed/generic-null".to_owned(),
                updated_at: 1,
                value: Value::Null,
            })],
        )
        .unwrap();

        let replay = call(
            &mut home,
            &mut service,
            keyed(
                "generic-null",
                LocalRequest::Stop {
                    task: "t1".to_owned(),
                },
            ),
        );
        assert_eq!(replay, LocalReply::Done);

        let save = call(
            &mut home,
            &mut service,
            keyed(
                "save-secret",
                LocalRequest::SaveSecret {
                    name: "API_KEY".to_owned(),
                    use_note: "secret-value".to_owned(),
                },
            ),
        );
        assert_eq!(save, LocalReply::Done);

        let records = home.records(Scope::Engine).unwrap();
        let generic = records
            .iter()
            .find(|r| r.key == "keyed/generic-null")
            .unwrap();
        assert!(generic.value.is_null());
        let secret = records
            .iter()
            .find(|r| r.key == "keyed/save-secret")
            .unwrap();
        assert!(secret.value.is_null(), "secret keyed record must stay null");
    }

    #[cfg(unix)]
    struct StubHost;
    #[cfg(unix)]
    impl execution::Host for StubHost {
        fn probe(&mut self, _harness: execution::Harness) -> Option<execution::Probe> {
            Some(execution::Probe {
                version: "1.0.0".into(),
                methods: vec![execution::Method::Subscription],
            })
        }
        fn authenticate(
            &mut self,
            _harness: execution::Harness,
            _method: execution::Method,
        ) -> execution::Authentication {
            execution::Authentication::Identity("codex-1".into())
        }
    }

    #[cfg(unix)]
    #[test]
    fn refresh_quota_reads_harness_models_and_keeps_last_value_on_failure() {
        use std::{fs, os::unix::fs::PermissionsExt};

        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        let data = root.path().join("data");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(data.join("logins").join("codex-1")).unwrap();
        let codex = bin.join("codex");
        let resets_at = view::millis() / 1_000 + 3 * 3_600;
        fs::write(
            &codex,
            format!(
                r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  printf 'codex 1.2.3\n'
  exit 0
fi
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{{"id":1,"result":{{"serverInfo":{{"name":"codex"}}}}}}\n'
      ;;
    *'"account/rateLimits/read"'*)
      printf '{{"id":2,"result":{{"rateLimits":{{"limitId":"codex","primary":{{"usedPercent":40,"windowDurationMins":300,"resetsAt":{resets_at}}}}}}}}}\n'
      ;;
    *'"model/list"'*)
      printf '{{"id":3,"result":{{"data":[{{"id":"gpt-5.4"}}]}}}}\n'
      exit 0
      ;;
  esac
done
"#
            ),
        )
        .unwrap();
        fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();

        let programs = Programs::confined(&bin, root.path());
        let (mut home, mut service) = open_using(&data, cloud::Runtime::default(), programs);
        let scrubber = execution::Scrubber::new([]).unwrap();
        execution::connect(
            &mut desktop::Journal(&mut home),
            &mut StubHost,
            &scrubber,
            execution::Harness::Codex,
            execution::Method::Subscription,
        )
        .unwrap();

        assert_eq!(
            call(&mut home, &mut service, LocalRequest::RefreshQuota),
            LocalReply::Done
        );
        let now = view::millis();
        let first = execution::standing(&desktop::Journal(&mut home), "codex-1", now).unwrap();
        let old = service
            .quota_polled
            .unwrap()
            .checked_sub(Duration::from_secs(1))
            .unwrap();
        service.take(
            &mut home,
            Report::Quota(
                old,
                vec![(
                    execution::Harness::Codex,
                    "codex-1".to_owned(),
                    Err("late".into()),
                )],
            ),
        );
        assert_eq!(
            execution::standing(&desktop::Journal(&mut home), "codex-1", now).unwrap(),
            first
        );
        assert_eq!(first.allowance, execution::Allowance::Fresh(60));
        assert_eq!(first.percent, Some(60));
        assert!(first.expected.is_some());
        assert!(first.read_at.is_some());
        assert!(!first.failed);
        execution::select_model(
            &mut desktop::Journal(&mut home),
            "planner",
            execution::Harness::Codex,
            &execution::Model {
                name: "gpt-5.4".into(),
                reasoning: None,
                speed: None,
            },
        )
        .unwrap();

        fs::write(&codex, "#!/bin/sh\nexit 1\n").unwrap();
        assert_eq!(
            call(&mut home, &mut service, LocalRequest::RefreshQuota),
            LocalReply::Done
        );
        assert_stale_hold(&mut home, first.read_at);
    }

    #[cfg(unix)]
    fn assert_stale_hold(home: &mut Coordinator, read_at: Option<u64>) {
        let second =
            execution::standing(&desktop::Journal(home), "codex-1", view::millis()).unwrap();
        assert_eq!(second.allowance, execution::Allowance::Stale(60));
        assert!(second.failed);
        assert!(
            !execution::available(
                &desktop::Journal(home),
                "codex-1",
                "codex",
                view::millis() / 1000
            )
            .unwrap()
        );
        assert_eq!(second.read_at, read_at);
    }

    #[test]
    fn developer_diagnostics_gated_to_dev_and_alpha() {
        let dir = tempfile::tempdir().unwrap();
        let (mut home, mut service) = open(dir.path());
        let export_path = dir.path().join("corpus.json");

        service.set_developer(false);
        for request in [
            LocalRequest::StartFreeze {
                threshold_ms: 250,
                limit: 16,
            },
            LocalRequest::StopFreeze,
            LocalRequest::ExportCorpus {
                path: export_path.to_string_lossy().into_owned(),
            },
        ] {
            assert!(
                matches!(
                    call(&mut home, &mut service, request),
                    LocalReply::Refused { .. }
                ),
                "normal build must refuse developer diagnostic requests"
            );
        }
        assert!(!export_path.exists());

        service.set_developer(true);
        assert_eq!(
            call(
                &mut home,
                &mut service,
                LocalRequest::StartFreeze {
                    threshold_ms: 250,
                    limit: 16,
                }
            ),
            LocalReply::Done
        );
        assert!(matches!(
            call(&mut home, &mut service, LocalRequest::StopFreeze),
            LocalReply::FreezeStopped { .. }
        ));
        assert!(matches!(
            call(
                &mut home,
                &mut service,
                LocalRequest::ExportCorpus {
                    path: export_path.to_string_lossy().into_owned(),
                }
            ),
            LocalReply::CorpusExported { .. }
        ));
        assert!(export_path.is_file());
    }
}

#[cfg(test)]
mod cloud_tests;
