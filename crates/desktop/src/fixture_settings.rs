use orbist_protocol::fleet::{self, Action as FleetAction};
use std::cell::RefCell;

use crate::card::Fact;
use crate::flows::{
    Build, Configuration, Constraint, Download, Enrollment, Feedback, Placement, Project, Voice,
    Workload,
};
use crate::sources::{
    Account, AccountChange, Action, Amount, Appearance, AppearanceSource, AutomationSource,
    BackgroundService, Call, CostKind, Day, Device, DeviceAction, DeviceBoard, DeviceSource,
    GeneralChoice, GeneralToggle, GeneralView, HeavySummary, Identity, Integration,
    IntegrationSource, IntelligenceBoard, IntelligenceSource, Level, Mate, ModelBoard, ModelSlot,
    ModelSource, ModelSpend, ObserveSource, PanelEntry, PanelSource, PhoneInvite, Process,
    ProjectChange, ProjectSettings, ProjectSource, REASONING, Rule, RuleChoice, RuleDraft, Runbook,
    RunbookSource, Secret, SecretBoard, SecretSource, Server, Shortage, SignIn, Standby,
    System1Config, System1Snapshot, System1Usage, TailscaleState, TaskRoute, TaskSpend, Tone,
    Trace, Turn, UsageBoard, UsageSource, WorkShare, cycle_panel, default_panels, move_panel,
};

pub struct FixtureSettings {
    pub fleet: RefCell<fleet::View>,
    pub(crate) cloud: RefCell<orbist_protocol::cloud::CloudView>,
    pub(crate) managed_usage: RefCell<Vec<orbist_protocol::cloud::Usage>>,
    pub(crate) reference: bool,
    general: RefCell<GeneralView>,
    appearance: RefCell<Appearance>,
    voice: RefCell<Voice>,
    projects: RefCell<Vec<ProjectSettings>>,
    projects_home: RefCell<String>,
    task_key: RefCell<String>,
    pub(crate) devices: RefCell<DeviceBoard>,
    pub models: RefCell<ModelBoard>,
    intelligence: RefCell<IntelligenceBoard>,
    forge: RefCell<crate::sources::ForgeBoard>,
    secrets: RefCell<SecretBoard>,
    integrations: RefCell<Vec<Integration>>,
    panels: RefCell<Vec<PanelEntry>>,
    runbooks: RefCell<Vec<Runbook>>,
    rules: RefCell<Vec<Rule>>,
    processes: RefCell<Vec<Process>>,
    pub(crate) heavy: RefCell<Option<HeavySummary>>,
    pub(crate) background_service: RefCell<Option<BackgroundService>>,
    feedback: RefCell<Feedback>,
    pub build: Build,
}

fn owned(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn tagged(mut settings: ProjectSettings) -> ProjectSettings {
    for (tag, note) in [
        ("bug", "Something that used to work and is broken now"),
        (
            "feature",
            "Something people can do that they could not before",
        ),
    ] {
        settings.project.tag(tag);
        settings.tag_notes.push((tag.to_owned(), note.to_owned()));
    }
    settings
}

fn project(
    id: u64,
    folder: &str,
    goal: &str,
    repositories: &[&str],
    counts: (u8, u8),
) -> ProjectSettings {
    orbist_trace::skip!("project only builds view elements from current state and changes nothing");
    ProjectSettings {
        project: Project::new(folder, goal, repositories),
        instructions: "AGENTS.md".to_owned(),
        shared_instructions: String::new(),
        private_instructions: String::new(),
        spec: "docs/product.md".to_owned(),
        delivery: 0,
        autonomy: 1,
        priority: "Normal".to_owned(),
        waiting: counts.0,
        working: counts.1,
        rigor: 1,
        appearance: [0, 0],
        cost_limit: 0,
        cap: None,
        grants: Vec::new(),
        batch: Vec::new(),
        id,
        accounts: 2,
        remote: repositories.first().map_or_else(String::new, |repository| {
            format!("github.com/octo-example/{repository}")
        }),
        working_branch: "orbist/work".to_owned(),
        default_branch: "main".to_owned(),
        selected_repository: 0,
        tag_notes: Vec::new(),
        ask_before_tools: false,
    }
}

fn device(name: &str, role: &str, address: &str, status: &str, accounts: &[&str]) -> Device {
    orbist_trace::skip!("Fixture device constructor for preview data");
    Device {
        node: None,
        name: name.to_owned(),
        role: role.to_owned(),
        address: address.to_owned(),
        status: status.to_owned(),
        accounts: owned(accounts),
        phone: false,
        restricted: false,
        progress: None,
        control_unavailable: None,
        route: None,
        last_contact_ms: None,
        desired_revision: None,
        applied_revision: None,
        drift: false,
        last_verified_ms: None,
    }
}

fn mate(name: &str, computer: &str, here: bool, action: &str) -> Mate {
    Mate {
        name: name.to_owned(),
        computer: computer.to_owned(),
        here,
        action: action.to_owned(),
    }
}

fn computers() -> Vec<Device> {
    let desktop = device(
        "octo-desktop",
        "this computer",
        "localhost",
        "Up to date",
        &["Claude · Personal", "Codex · Work"],
    );
    let studio = device("studio-mac", "", "studio.local", "Up to date", &[]);
    let mut server = device(
        "home-server",
        "",
        "100.64.0.7",
        "Updating 42%",
        &["Claude · Personal"],
    );
    server.progress = Some(42);
    let mut laptop = device("laptop", "", "100.64.0.12", "added 2w ago", &[]);
    laptop.restricted = true;
    let mut phone = device("iPhone", "phone", "paired", "Up to date", &[]);
    phone.phone = true;
    vec![desktop, studio, server, laptop, phone]
}

fn refusal_rows(refusals: &[Constraint]) -> Vec<(String, String)> {
    orbist_trace::skip!("Builds sample device explanations");
    refusals
        .iter()
        .map(|constraint| {
            let (name, reason) = constraint.refusal();
            (name.to_owned(), reason.to_owned())
        })
        .collect()
}

fn devices() -> DeviceBoard {
    orbist_trace::skip!("Builds sample devices");
    orbist_trace::skip!("Fixture data for previews");
    let mut configuration = Configuration::machine_default("Studio");
    configuration.override_in_project("Harness", "codex");
    let pair = |one: &str, two: &str| (one.to_owned(), two.to_owned());
    DeviceBoard {
        policies: Vec::new(),
        devices: computers(),
        standby: Standby {
            handoff: None,
            can_take_over: false,
            active: "this computer".to_owned(),
            checkpoint: "14:02, event 812".to_owned(),
            gap: Some("home-server is 3 events behind".to_owned()),
            witness: Some("laptop, voting only".to_owned()),
            election: Some("blocked: only one vote is reachable".to_owned()),
            remedy: Some("Wake home-server, or keep this computer on".to_owned()),
            successor: None,
        },
        placement: Placement {
            recommended: Workload::Balanced,
            chosen: None,
        },
        configuration,
        enrollment: None,
        moving: Some(("home-server".to_owned(), 60)),
        refusals: refusal_rows(&[Constraint::Availability, Constraint::Quota]),
        home_move: None,
        mates: vec![
            mate("Studio first mate", "this computer", true, "Leave"),
            mate("Home first mate", "home-server", false, "Take over"),
            mate("Travel first mate", "laptop", false, "Switch"),
        ],
        update: Some(pair("home-server", "0.8.20")),
        connections: vec![
            pair("100.64.0.21:7421", "added 3d ago"),
            pair("office-nuc.tail.ts.net", "added 2w ago"),
        ],
        tailscale: TailscaleState::Joined("100.64.0.3".to_owned()),
        requests: Vec::new(),
        invite: None,
        discovered: Vec::new(),
        pairing: None,
        configurations: Vec::new(),
    }
}

fn integration(
    name: &str,
    signed_in: Option<&str>,
    server: Server,
    actions: &[(&str, bool, bool)],
) -> Integration {
    orbist_trace::skip!("Fixture integration row for previews");
    Integration {
        name: name.to_owned(),
        signed_in: signed_in.map(str::to_owned),
        healthy: true,
        checked_at: None,
        checked: true,
        paused: false,
        server,
        actions: actions
            .iter()
            .map(|&(name, ask, on)| Action {
                name: name.to_owned(),
                ask,
                on,
            })
            .collect(),
    }
}

fn integrations() -> Vec<Integration> {
    let mut slack = integration(
        "Slack",
        Some("#crew"),
        Server::Service,
        &[
            ("Read channels", false, true),
            ("Post messages", true, false),
            ("Read threads", false, true),
        ],
    );
    slack.healthy = false;
    vec![
        integration(
            "GitHub",
            Some("octo-example"),
            Server::Service,
            &[
                ("Read repositories", false, true),
                ("Open pull requests", true, true),
                ("Merge pull requests", true, true),
                ("Create issues", true, false),
                ("Delete branches", true, false),
            ],
        ),
        integration(
            "Google",
            Some("octo@example.com"),
            Server::Service,
            &[
                ("Read mail", false, true),
                ("Send mail", true, false),
                ("Read calendar", false, true),
                ("Change calendar", true, false),
            ],
        ),
        slack,
        integration(
            "mcp-files",
            None,
            Server::Coordinator {
                command: "./tools/mcp-files --API_TOKEN=abc123".to_owned(),
                host: "home-server".to_owned(),
            },
            &[("List files", false, true), ("Write files", true, true)],
        ),
        integration(
            "Team search",
            None,
            Server::Addressed {
                url: "mcp.example.invalid".to_owned(),
            },
            &[("Search", false, true)],
        ),
        integration("Old computer tool", None, Server::Unknown, &[]),
    ]
}

use orbist_engine::work::BUILT_IN;

const YOURS: [(&str, &str, &str, bool, bool); 2] = [
    (
        "Release checklist",
        "bars",
        "Steps before every release of the app",
        true,
        false,
    ),
    (
        "Weekly tidy",
        "trash",
        "Close stale branches and old drafts",
        false,
        false,
    ),
];

fn runbooks() -> Vec<Runbook> {
    BUILT_IN
        .iter()
        .map(|entry| (entry, false))
        .chain(YOURS.iter().map(|entry| (entry, true)))
        .map(|(&(name, icon, hint, on, experimental), yours)| Runbook {
            name: name.to_owned(),
            hint: hint.to_owned(),
            on,
            yours,
            icon,
            experimental,
        })
        .collect()
}

struct Entry {
    name: &'static str,
    project: &'static str,
    icon: &'static str,
    when: &'static str,
    what: &'static str,
    next_run: &'static str,
}

fn rule(entry: &Entry, approved: bool) -> Rule {
    let mut rule = Rule {
        name: entry.name.to_owned(),
        project: entry.project.to_owned(),
        when: entry.when.to_owned(),
        what: entry.what.to_owned(),
        only_if: String::new(),
        next_run: entry.next_run.to_owned(),
        approved: None,
        paused: false,
        icon: entry.icon,
        minutes: 30,
        zone: "Europe/Berlin".to_owned(),
    };
    if approved {
        rule.approved = Some(rule.declared());
    }
    rule
}

fn rules() -> Vec<Rule> {
    let morning = Entry {
        name: "Morning review",
        project: "orbist",
        icon: "clock",
        when: "every day at 08:30",
        what: "Look over what landed overnight, then tell me what needs me first.",
        next_run: "in 3h · 08:30",
    };
    let sweep = Entry {
        name: "Dependency sweep",
        project: "orbist",
        icon: "calendar",
        when: "every Monday at 09:00",
        what: "Update dependencies and open one pull request.",
        next_run: "Mon 09:00",
    };
    let email = Entry {
        name: "New email from a customer",
        project: "support-site",
        icon: "bolt",
        when: "a customer writes",
        what: "Read the message and draft an answer.",
        next_run: "when it happens",
    };
    let release = Entry {
        name: "Release day check",
        project: "mobile-app",
        icon: "check-circle",
        when: "every Friday at 16:00",
        what: "Run the release checklist.",
        next_run: "Fri 16:00",
    };
    let changelog = Entry {
        name: "Weekly changelog",
        project: "docs",
        icon: "calendar",
        when: "every Friday at 15:00",
        what: "Write the changelog from what merged.",
        next_run: "Fri 15:00",
    };
    let mut release = rule(&release, true);
    release.paused = true;
    vec![
        rule(&morning, false),
        rule(&sweep, true),
        rule(&email, true),
        release,
        rule(&changelog, false),
    ]
}

fn processes() -> Vec<Process> {
    let process = |name: &str, checked: &str, computer: &str| Process {
        name: name.to_owned(),
        checked: checked.to_owned(),
        computer: computer.to_owned(),
    };
    vec![
        process("Dev server on port 3000", "checked 2m ago", "this computer"),
        process("Build watcher", "checked 14m ago", "studio-mac"),
    ]
}

fn feedback() -> Feedback {
    let mut feedback = Feedback::default();
    feedback.correct("use sentence case");
    feedback.correct("use sentence case");
    feedback
}

impl FixtureSettings {
    pub fn set_refusals(&self, refusals: &[Constraint]) {
        orbist_trace::skip!("Sets example refusal messages");
        self.devices.borrow_mut().refusals = refusal_rows(refusals);
    }
}

fn fleet_view() -> fleet::View {
    orbist_trace::skip!(
        "fleet_view only builds view elements from current state and changes nothing"
    );
    fleet::View {
        projects: (1..=3)
            .map(|id| fleet::Project {
                id,
                living_spec: true,
                placement: if id == 1 {
                    fleet::Placement::Here
                } else {
                    fleet::Placement::Auto
                },
                local_only: id == 1,
            })
            .collect(),
        workers: vec![fleet::Worker {
            id: orbist_protocol::NodeKey("studio-mac".into()),
            name: "studio-mac".into(),
            mode: fleet::Participation::Automatic,
            projects: vec![2],
            last_contact_ms: crate::sources::fleet_time(),
            observed_ms: crate::sources::fleet_time(),
            free_slots: 2,
            reason: None,
        }],
        ..fleet::View::default()
    }
}

fn preview_general() -> GeneralView {
    orbist_trace::skip!("Preview defaults only");
    GeneralView {
        start_at_login: GeneralToggle {
            on: false,
            unsupported: None,
        },
        notify: GeneralToggle {
            on: true,
            unsupported: None,
        },
        show_in_dock: GeneralToggle {
            on: false,
            unsupported: Some(tr!("Mac only").to_owned()),
        },
        keep_files: true,
        keep_days: 0,
    }
}

impl Default for FixtureSettings {
    fn default() -> Self {
        orbist_trace::skip!("Fixture defaults only");
        let secret = |name: &str, use_note: &str, protected| Secret {
            name: name.to_owned(),
            use_note: use_note.to_owned(),
            protected,
        };
        Self {
            general: RefCell::new(preview_general()),
            appearance: RefCell::new(Appearance {
                theme: 0,
                language: "English".to_owned(),
                scale: 100,
                reduced_motion: false,
                wash: 40,
                volume: 60,
                crew_model_names: true,
                side_by_side: true,
                keep_maximized: false,
                pause_when_away: true,
                notice_sound: true,
                card_size: 0,
                group_crew: true,
                app_font: 0,
                reading_font: 0,
                code_font: 0,
                style: 0,
            }),
            voice: RefCell::new(Voice {
                download: Download::Ready,
                muted: false,
                music: false,
                volume: 60,
            }),
            projects_home: RefCell::new("~/work".into()),
            task_key: RefCell::new("INF".to_owned()),
            fleet: RefCell::new(fleet_view()),
            projects: RefCell::new(vec![
                project(
                    1,
                    "~/work/fieldnotes",
                    "Make field research searchable",
                    &[],
                    (0, 1),
                ),
                project(
                    2,
                    "~/work/orbist",
                    "A local-first workspace",
                    &["orbist"],
                    (1, 1),
                ),
                tagged(project(
                    3,
                    "~/work/apps",
                    "Two apps, one goal",
                    &["ios", "web"],
                    (0, 0),
                )),
            ]),
            devices: RefCell::new(devices()),
            cloud: RefCell::new(crate::fixture_cloud::sample()),
            managed_usage: RefCell::new(crate::fixture_cloud::seeded().map_or_else(
                |_| Vec::new(),
                |ledger| crate::fixture_cloud::ledger_usage(&ledger),
            )),
            reference: false,
            models: RefCell::new(models()),
            intelligence: RefCell::new(intelligence()),
            forge: RefCell::default(),
            secrets: RefCell::new(SecretBoard {
                keyring: "system keyring".to_owned(),
                unlocked: true,
                secrets: vec![
                    secret("NPM_TOKEN", "codex may use it for FM3K-121", false),
                    secret("STRIPE_TEST_KEY", "codex may use it for FM3K-112", false),
                    secret("SENTRY_DSN", "claude may use it for FM3K-108", false),
                    secret("OPENAI_API_KEY", "not in use", false),
                    secret("DEPLOY_SSH_KEY", "not in use", true),
                    secret("PROD_DB_URL", "not in use", true),
                ],
                sites: vec![("linear.app".to_owned(), 2), ("vercel.com".to_owned(), 3)],
                scopes: Vec::new(),
                reads: vec![8, 3, 14, 6, 4, 19, 11, 2, 7, 16, 5, 9, 4, 13],
            }),
            integrations: RefCell::new(integrations()),
            panels: RefCell::new(default_panels()),
            runbooks: RefCell::new(runbooks()),
            rules: RefCell::new(rules()),
            processes: RefCell::new(processes()),
            heavy: RefCell::new(None),
            background_service: RefCell::new(None),
            feedback: RefCell::new(feedback()),
            build: if cfg!(debug_assertions) {
                Build::Development
            } else {
                Build::Normal
            },
        }
    }
}

impl AppearanceSource for FixtureSettings {
    fn appearance(&self) -> Appearance {
        self.appearance.borrow().clone()
    }
    fn set_appearance(&self, appearance: Appearance) {
        *self.appearance.borrow_mut() = appearance;
    }
    fn voice(&self) -> Voice {
        self.voice.borrow().clone()
    }
    fn set_voice(&self, voice: Voice) {
        *self.voice.borrow_mut() = voice;
    }
}

impl ProjectSource for FixtureSettings {
    fn projects(&self) -> Vec<ProjectSettings> {
        self.projects.borrow().clone()
    }
    fn add_project(&self, folder: &str, goal: &str) -> Result<(), String> {
        orbist_trace::skip!(
            "<FixtureSettings as ProjectSource>::add_project only builds view elements from current state and changes nothing"
        );
        let mut fleet = self.fleet.borrow_mut();
        let id = fleet.projects.last().map_or(1, |p| p.id + 1);
        fleet.projects.push(fleet::Project {
            id,
            living_spec: true,
            placement: fleet::Placement::Here,
            local_only: true,
        });
        self.projects
            .borrow_mut()
            .push(project(id, folder, goal, &[], (0, 0)));
        Ok(())
    }
    fn set_project_appearance(&self, index: usize, pair: [u8; 2]) {
        orbist_trace::skip!("Project settings service records appearance edits");
        if let Some(p) = self.projects.borrow_mut().get_mut(index) {
            p.appearance = pair;
        }
    }
    fn set_delivery(&self, index: usize, delivery: usize) {
        if let Some(project) = self.projects.borrow_mut().get_mut(index) {
            project.delivery = delivery;
        }
    }
    fn projects_home(&self) -> String {
        orbist_trace::skip!("Preview folder preference");
        self.projects_home.borrow().clone()
    }
    fn set_projects_home(&self, path: &str) -> Result<(), String> {
        orbist_trace::skip!("Preview folder stays in memory");
        path.clone_into(&mut self.projects_home.borrow_mut());
        Ok(())
    }
    fn task_key(&self) -> String {
        self.task_key.borrow().clone()
    }
    fn set_task_key(&self, key: &str) {
        key.clone_into(&mut self.task_key.borrow_mut());
    }
    fn change_project(&self, index: usize, change: &ProjectChange) {
        orbist_trace::skip!(
            "<FixtureSettings as ProjectSource>::change_project only builds view elements from current state and changes nothing"
        );
        let mut projects = self.projects.borrow_mut();
        if *change == ProjectChange::Remove {
            if index < projects.len() {
                let removed = projects.remove(index);
                self.fleet
                    .borrow_mut()
                    .projects
                    .retain(|p| p.id != removed.id);
            }
            return;
        }
        let Some(settings) = projects.get_mut(index) else {
            return;
        };
        match change {
            ProjectChange::Rename(name) => settings.project.rename(name),
            ProjectChange::Tag(tag) => settings.project.tag(tag),
            ProjectChange::Cap(cap) => {
                settings.cap = Some(*cap);
                settings.cost_limit = 1;
            }
            ProjectChange::Grant(action, on) => {
                settings.grants.retain(|a| a != action);
                if *on {
                    settings.grants.push(action.clone());
                }
            }
            ProjectChange::Rigor(rigor) => settings.rigor = *rigor,
            ProjectChange::CostLimit(limit) => settings.cost_limit = *limit,
            ProjectChange::Priority(priority) => priority.clone_into(&mut settings.priority),
            ProjectChange::SpecPath(path) => path.clone_into(&mut settings.spec),
            ProjectChange::AskBeforeTools(enabled) => settings.ask_before_tools = *enabled,
            ProjectChange::Remove => {}
        }
    }
    fn select_repository(&self, project: usize, repository: usize) {
        orbist_trace::skip!("Selects a fixture repository row");
        if let Some(settings) = self.projects.borrow_mut().get_mut(project) {
            settings.selected_repository = repository;
        }
    }
    fn set_autonomy(&self, index: usize, autonomy: usize) {
        if let Some(project) = self.projects.borrow_mut().get_mut(index) {
            project.autonomy = autonomy;
        }
    }
}

fn preview_move(
    view: &mut fleet::View,
    attempt: &orbist_domain::tasks::AttemptRef,
    worker: &orbist_protocol::NodeKey,
) -> Option<()> {
    orbist_trace::skip!(
        "preview_move only builds view elements from current state and changes nothing"
    );
    let source = view
        .attempts
        .iter()
        .find(|a| a.id == *attempt && a.movable && a.worker != *worker)?;
    let project = view
        .projects
        .iter()
        .find(|p| p.id == source.project && !p.local_only)?;
    let target = view.workers.iter().find(|w| {
        w.id == *worker
            && w.projects.contains(&project.id)
            && crate::sources::worker_exclusions(w, crate::sources::fleet_time()).is_empty()
    })?;
    let id = format!(
        "{}:{}:{}",
        attempt.task_id.0, attempt.attempt_id.0, worker.0
    );
    view.proposals.retain(|p| p.id != id);
    view.proposals.push(fleet::Proposal {
        id: id.clone(),
        title: attempt.task_id.0.clone(),
        detail: target.name.clone(),
        blocked: false,
        action: FleetAction::ConfirmMove { id },
    });
    Some(())
}

fn preview_retirement_proposal(
    view: &mut fleet::View,
    worker: &orbist_protocol::NodeKey,
) -> Option<()> {
    orbist_trace::skip!(
        "preview_retirement_proposal only builds view elements from current state and changes nothing"
    );
    let name = view.workers.iter().find(|w| w.id == *worker)?.name.clone();
    view.proposals.retain(|p| p.id != worker.0);
    view.proposals.push(fleet::Proposal {
        id: worker.0.clone(),
        title: name,
        detail: tr!("No active tasks").into(),
        blocked: false,
        action: FleetAction::Retire {
            worker: worker.clone(),
        },
    });
    Some(())
}

impl DeviceSource for FixtureSettings {
    fn fleet(&self) -> fleet::View {
        orbist_trace::skip!(
            "<FixtureSettings as DeviceSource>::fleet only builds view elements from current state and changes nothing"
        );
        self.fleet.borrow().clone()
    }

    fn fleet_action(&self, action: &FleetAction) -> Result<(), String> {
        orbist_trace::skip!(
            "<FixtureSettings as DeviceSource>::fleet_action only builds view elements from current state and changes nothing"
        );
        let mut view = self.fleet.borrow_mut();
        let refused = || tr!("This choice is no longer available").to_owned();
        match action {
            FleetAction::Learning { enabled } => view.learning = *enabled,
            FleetAction::LivingSpec { project, enabled } => {
                view.projects
                    .iter_mut()
                    .find(|p| p.id == *project)
                    .ok_or_else(refused)?
                    .living_spec = *enabled;
            }
            FleetAction::Place { project, placement } => {
                if let fleet::Placement::Worker(id) = placement
                    && !view.workers.iter().any(|w| {
                        w.id == *id
                            && w.projects.contains(project)
                            && crate::sources::worker_exclusions(w, crate::sources::fleet_time())
                                .is_empty()
                    })
                {
                    return Err(refused());
                }
                let p = view
                    .projects
                    .iter_mut()
                    .find(|p| p.id == *project)
                    .ok_or_else(refused)?;
                if p.local_only && *placement != fleet::Placement::Here {
                    return Err(refused());
                }
                p.placement.clone_from(placement);
            }
            FleetAction::Participate { worker, mode } => {
                view.workers
                    .iter_mut()
                    .find(|w| w.id == *worker)
                    .ok_or_else(refused)?
                    .mode = *mode;
            }
            FleetAction::Stop { attempt } | FleetAction::StopTree { attempt } => {
                let source = view
                    .attempts
                    .iter_mut()
                    .find(|a| a.id == *attempt && a.active)
                    .ok_or_else(refused)?;
                tr!("Stop requested").clone_into(&mut source.state);
                source.active = false;
                source.movable = false;
                view.proposals.retain(|p| {
                    !matches!(p.action, FleetAction::ConfirmMove { .. })
                        || p.title != attempt.task_id.0
                });
            }
            FleetAction::PreviewMove { attempt, worker } => {
                preview_move(&mut view, attempt, worker).ok_or_else(refused)?;
            }
            FleetAction::PreviewRetirement { worker } => {
                preview_retirement_proposal(&mut view, worker).ok_or_else(refused)?;
            }
            FleetAction::AbortRetirement { worker } => {
                view.proposals.retain(|p| p.id != worker.0);
            }
            FleetAction::EmergencyRevoke { worker, .. } => {
                view.proposals.retain(|p| p.id != worker.0);
                view.workers.retain(|w| w.id != *worker);
                self.device_action(&worker.0, DeviceAction::Remove);
            }
            FleetAction::Cancel { id } | FleetAction::ReviewHost { id, allow: false } => {
                view.proposals.retain(|p| p.id != *id);
            }
            FleetAction::ConfirmMove { .. }
            | FleetAction::Retire { .. }
            | FleetAction::ReviewHost { allow: true, .. } => {
                let index = view
                    .proposals
                    .iter()
                    .position(|p| !p.blocked && p.action == *action)
                    .ok_or_else(refused)?;
                view.proposals.remove(index);
                if let FleetAction::Retire { worker } = action {
                    view.workers.retain(|w| w.id != *worker);
                    self.device_action(&worker.0, DeviceAction::Remove);
                }
            }
        }
        Ok(())
    }

    fn cloud(&self) -> Option<orbist_protocol::cloud::CloudView> {
        Some(self.cloud.borrow().clone())
    }
    fn cloud_request(
        &self,
        request: orbist_protocol::LocalRequest,
    ) -> Result<orbist_protocol::LocalReply, String> {
        crate::fixture_cloud::request(
            &mut self.cloud.borrow_mut(),
            &self.managed_usage.borrow(),
            request,
        )
    }
    fn cloud_details(&self) -> crate::cloud::Details {
        crate::fixture_cloud::details(self.reference)
    }
    fn decide_desktop(&self, request: &orbist_protocol::DesktopRequest, _: bool) {
        self.devices
            .borrow_mut()
            .requests
            .retain(|item| item != request);
    }

    fn invite_phone(&self) {
        self.devices.borrow_mut().invite = Some(PhoneInvite {
            link: "orbist://join?as=view&at=100.64.0.1:47624&key=fixture-pin&code=fixture-code"
                .to_owned(),
            minutes_left: Some(10),
        });
    }

    fn revoke_invites(&self) {
        self.devices.borrow_mut().invite = None;
    }

    fn devices(&self) -> DeviceBoard {
        self.devices.borrow().clone()
    }
    fn set_preset(&self, preset: Workload) {
        self.devices.borrow_mut().placement.choose(preset);
    }
    fn set_enrollment(&self, enrollment: Option<Enrollment>) {
        self.devices.borrow_mut().enrollment = enrollment;
    }
    fn device_action(&self, name: &str, action: DeviceAction) {
        orbist_trace::skip!("Fixture device action mutates in-memory preview state only");
        let mut board = self.devices.borrow_mut();
        match action {
            DeviceAction::Remove => board.devices.retain(|device| device.name != name),
            DeviceAction::Update | DeviceAction::Restart => {
                for device in &mut board.devices {
                    if device.name == name {
                        let status = if action == DeviceAction::Update {
                            "Updating 0%"
                        } else {
                            "Restarting"
                        };
                        status.clone_into(&mut device.status);
                        device.progress = (action == DeviceAction::Update).then_some(0);
                    }
                }
            }
            DeviceAction::Rename(new_name) => {
                for device in &mut board.devices {
                    if device.name == name {
                        device.name.clone_from(&new_name);
                    }
                }
            }
            DeviceAction::ChangeAddress(address) => {
                for device in &mut board.devices {
                    if device.name == name {
                        device.address.clone_from(&address);
                    }
                }
            }
            DeviceAction::PhoneAuthority(_)
            | DeviceAction::MoveHome
            | DeviceAction::AppointStandby
            | DeviceAction::AppointWitness => {}
        }
    }
    fn end_connection(&self, address: &str) {
        self.devices
            .borrow_mut()
            .connections
            .retain(|(known, _)| known != address);
    }
    fn retry_move(&self) {
        if let Some((_, progress)) = &mut self.devices.borrow_mut().moving {
            *progress = 100;
        }
    }
}

fn models() -> ModelBoard {
    use crate::sources::DecisionTarget::{CheapestSlotted, Clairic, Clef, Jev};
    orbist_trace::skip!("models only builds view elements from current state and changes nothing");
    let level = |name: &str, preferred: &str, fallback: &str, reasoning: &str| Level {
        name: name.to_owned(),
        preferred: preferred.to_owned(),
        fallback: fallback.to_owned(),
        reasoning: reasoning.to_owned(),
    };
    let task = |kind: &str, model: &str, reasoning: &str| TaskRoute {
        kind: kind.to_owned(),
        model: model.to_owned(),
        reasoning: reasoning.to_owned(),
    };
    let route = |label: &str, value: &str| (label.to_owned(), value.to_owned());
    ModelBoard {
        limits: orbist_engine::execution::limits::Limits::default(),
        system1: Some(System1Snapshot {
            machine: "studio-mac".into(),
            project: None,
            revision: 4,
            applied_revision: 4,
            effective: System1Config {
                enabled: false,
                chain: vec![Clef, Clairic, Jev, CheapestSlotted],
                skills: true,
                compress: true,
                prune: true,
                terse: false,
                standalone: true,
            },
            pending: None,
            hooks: owned(&["Claude", "Codex", "OpenCode"]),
            outage: false,
        }),
        levels: vec![
            level("low", "claude-haiku-5-5", "gpt-5.5-mini", "Low"),
            level("medium", "claude-sonnet-5-5", "gpt-5.5", "Medium"),
            level("high", "gpt-5.5", "claude-sonnet-5-5", "High"),
            level("premium", "claude-fable-5", "gpt-5.5", "High"),
        ],
        decisions: "claude-haiku-5-5".to_owned(),
        decisions_uses: "10 uses, such as reviewing crew actions".to_owned(),
        web_search: "Built in".to_owned(),
        web_search_uses: 0,
        web_search_active: false,
        image: "gpt-image-1".to_owned(),
        image_uses: 0,
        image_active: false,
        routing_mode: 0,
        compare: "Cost and speed".to_owned(),
        tasks: vec![
            task("Plan", "claude-fable-5", "High"),
            task("Build", "claude-sonnet-5-5", "Medium"),
            task("Fix", "gpt-5.5", "Medium"),
            task("Research", "gpt-5.5", "High"),
            task("Review", "claude-fable-5", "High"),
        ],
        ask_above: "5.00".to_owned(),
        summarize: 0,
        reporting: true,
        skills: "research-notes (User), release-checklist (Project)".to_owned(),
        route: vec![
            route("Chosen", "claude-sonnet-5-5 on the work account"),
            route("Skipped", "personal account: policy forbids this project"),
            route("Waiting", "the work account resets in 2h 10m"),
            route("Allowance", "about 40% left, estimated"),
        ],
    }
}

impl ModelSource for FixtureSettings {
    fn edit_system1(&self, config: &System1Config) -> Result<(), String> {
        orbist_trace::skip!(
            "<FixtureSettings as ModelSource>::edit_system1 only builds view elements from current state and changes nothing"
        );
        if let Some(s) = &mut self.models.borrow_mut().system1 {
            s.revision += 1;
            s.pending = Some(config.clone());
        }
        Ok(())
    }
    fn models(&self) -> ModelBoard {
        self.models.borrow().clone()
    }
    fn set_limits(&self, limits: &orbist_engine::execution::limits::Limits) -> Result<(), String> {
        orbist_trace::skip!("Update the interactive preview only");
        self.models.borrow_mut().limits.clone_from(limits);
        Ok(())
    }
    fn set_routing_mode(&self, mode: usize) {
        self.models.borrow_mut().routing_mode = mode;
    }
    fn set_model(&self, slot: ModelSlot, model: &str) {
        let mut board = self.models.borrow_mut();
        let target = match slot {
            ModelSlot::Level(index) => board.levels.get_mut(index).map(|row| &mut row.preferred),
            ModelSlot::Task(index) => board.tasks.get_mut(index).map(|row| &mut row.model),
            ModelSlot::Decisions => Some(&mut board.decisions),
            ModelSlot::Image => Some(&mut board.image),
            ModelSlot::Mate => None,
        };
        if let Some(target) = target {
            model.clone_into(target);
        } else if slot == ModelSlot::Mate {
            model.clone_into(&mut self.intelligence.borrow_mut().mate_model);
        }
    }
    fn set_reasoning(&self, slot: ModelSlot, reasoning: usize) {
        let name = REASONING.get(reasoning).copied().unwrap_or("Medium");
        let mut board = self.models.borrow_mut();
        let target = match slot {
            ModelSlot::Level(index) => board.levels.get_mut(index).map(|row| &mut row.reasoning),
            ModelSlot::Task(index) => board.tasks.get_mut(index).map(|row| &mut row.reasoning),
            _ => None,
        };
        if let Some(target) = target {
            name.clone_into(target);
        }
    }
    fn set_summarize(&self, choice: usize) {
        self.models.borrow_mut().summarize = choice;
    }
    fn set_reporting(&self, on: bool) {
        self.models.borrow_mut().reporting = on;
    }

    fn configure_media_provider(
        &self,
        kind: orbist_protocol::MediaKind,
        name: &str,
        model: &str,
        _endpoint: &str,
        _api_key: Option<&str>,
    ) -> Result<(), String> {
        orbist_trace::skip!("FixtureSettings only updates in-memory fixture state");
        let name = name.trim();
        if name.is_empty() {
            return Err("provider name is required".to_owned());
        }
        let mut board = self.models.borrow_mut();
        match kind {
            orbist_protocol::MediaKind::Search => {
                name.clone_into(&mut board.web_search);
                board.web_search_active = true;
            }
            orbist_protocol::MediaKind::Image => {
                board.image = if model.trim().is_empty() {
                    name.to_owned()
                } else {
                    model.trim().to_owned()
                };
                board.image_active = true;
            }
        }
        Ok(())
    }

    fn withdraw_media_provider(&self, kind: orbist_protocol::MediaKind) -> Result<(), String> {
        orbist_trace::skip!("FixtureSettings only updates in-memory fixture state");
        let mut board = self.models.borrow_mut();
        match kind {
            orbist_protocol::MediaKind::Search => {
                "Withdrawn".clone_into(&mut board.web_search);
                board.web_search_active = false;
            }
            orbist_protocol::MediaKind::Image => {
                "Withdrawn".clone_into(&mut board.image);
                board.image_active = false;
            }
        }
        Ok(())
    }
}

const WORKS: [&str; 4] = ["All", "First mate", "orbist", "docs-site"];

fn amount(tokens: &str, cost: &str) -> Amount {
    orbist_trace::skip!("Fixture helper constructing sample estimated usage amounts");
    Amount {
        tokens: tokens.to_owned(),
        cost: cost.to_owned(),
        cost_kind: CostKind::Estimated,
    }
}

fn date(ago: u16) -> String {
    let day = 14_i32 - i32::from(ago);
    match day {
        1.. => format!("Dec {day}"),
        -29..=0 => format!("Nov {}", 30 + day),
        -60..=-30 => format!("Oct {}", 61 + day),
        _ => format!("Sep {}", 91 + day),
    }
}

fn daily(days: u16) -> Vec<Day> {
    (0..days)
        .rev()
        .map(|ago| {
            let share = u8::try_from(30 + (u32::from(ago) * 37 + 25) % 70).unwrap_or(50);
            let tokens = if ago == 0 {
                394
            } else {
                u32::from(share) * 7 + 2
            };
            Day {
                date: date(ago),
                amount: amount(
                    &format!("{tokens}k"),
                    &format!("${}.{:02}", tokens / 400, tokens % 100),
                ),
                share,
            }
        })
        .collect()
}

fn model_spend(
    model: &str,
    provider: &str,
    spent: Amount,
    share: u8,
    parts: [&str; 4],
) -> ModelSpend {
    let [input, output, read, write] = parts;
    ModelSpend {
        model: model.to_owned(),
        provider: provider.to_owned(),
        amount: spent,
        share,
        parts: [
            (input.to_owned(), 100),
            (output.to_owned(), 17),
            (read.to_owned(), 64),
            (write.to_owned(), 12),
        ],
    }
}

fn task_spend(
    key: &str,
    title: &str,
    provider: &str,
    spent: Amount,
    rank: u32,
    tone: Tone,
) -> TaskSpend {
    TaskSpend {
        key: key.to_owned(),
        title: title.to_owned(),
        provider: provider.to_owned(),
        amount: spent,
        rank,
        tone,
    }
}

fn savings(days: u16) -> Vec<System1Usage> {
    let (managed, cli) = match days {
        7 => ((1_599_920, 209_988, 24_000), (80, Some(12), Some(10_000))),
        90 => ((19_000_000, 2_300_000, 368_000), (200_000, None, None)),
        _ => (
            (5_600_000, 740_000, 118_000),
            (1_200_000, Some(150_000), Some(24_000)),
        ),
    };
    vec![
        System1Usage {
            hooks: vec![],
            before: managed.0 + 1_000_000,
            after: 1_000_000,
            input: Some(managed.1 - 10_000),
            output: Some(10_000),
            usd_micros: Some(managed.2),
        },
        System1Usage {
            hooks: if days == 7 {
                owned(&["Claude"])
            } else {
                owned(&["Claude", "Codex", "OpenCode"])
            },
            before: cli.0 + 40,
            after: 40,
            input: cli.1.map(|tokens| tokens - 2),
            output: Some(2),
            usd_micros: cli.2,
        },
    ]
}

impl UsageSource for FixtureSettings {
    fn works(&self) -> Vec<String> {
        owned(&WORKS)
    }
    fn usage(&self, days: u16, work: usize) -> UsageBoard {
        orbist_trace::skip!("Read fixture data for the interactive settings preview");
        let share = |name: &str, share| WorkShare {
            name: name.to_owned(),
            share,
        };
        let mut work_shares = vec![
            share("First mate", 34),
            share("orbist", 38),
            share("docs-site", 19),
            share("Other work", 9),
        ];
        if let Some(chosen) = WORKS.get(work).filter(|_| work > 0) {
            work_shares.retain(|entry| entry.name == *chosen);
        }
        UsageBoard {
            context_days: Vec::new(),
            savings: savings(days),
            days,
            total: amount("18.4M", "$42.10"),
            per_day: amount("613k", "$1.40"),
            per_task: amount("219k", "$1.36"),
            daily: daily(days),
            work: work_shares,
            models: vec![
                model_spend(
                    "gpt-5.5-codex",
                    "Codex",
                    amount("7.0M", "$17.80"),
                    100,
                    ["3.6M", "629k", "2.3M", "420k"],
                ),
                model_spend(
                    "claude-sonnet-5-5",
                    "Claude",
                    amount("5.7M", "$15.10"),
                    81,
                    ["2.9M", "510k", "2.0M", "290k"],
                ),
                model_spend(
                    "gemini-3-pro",
                    "Antigravity",
                    amount("3.1M", "$5.90"),
                    44,
                    ["1.8M", "240k", "900k", "160k"],
                ),
                model_spend(
                    "composer-2",
                    "Cursor",
                    amount("1.7M", "$3.30"),
                    24,
                    ["1.0M", "150k", "480k", "70k"],
                ),
            ],
            recent: recent_tasks(),
            shortages: vec![Shortage {
                affected: "FM3K-118 and FM3K-120".to_owned(),
                shortfall: "Claude allowance, about 30 minutes early".to_owned(),
                resets: None,
                remedy: "move to Codex or wait".to_owned(),
            }],
            stale_as_of: None,
        }
    }
}

fn recent_tasks() -> Vec<TaskSpend> {
    vec![
        task_spend(
            "FM3K-112",
            "Fit routing on one row",
            "Codex",
            amount("307k", "$1.84"),
            307,
            Tone::Fine,
        ),
        task_spend(
            "FM3K-108",
            "Compact record routing",
            "Claude",
            amount("475k", "$2.40"),
            475,
            Tone::Fine,
        ),
        task_spend(
            "FM3K-097",
            "Fix session copy symlinks",
            "Cursor",
            amount("77k", "$0.31"),
            77,
            Tone::Failed,
        ),
        task_spend(
            "FM3K-121",
            "Codex output truncation",
            "Codex",
            amount("981k", "$0.62"),
            981,
            Tone::Warning,
        ),
        task_spend(
            "FM3K-104",
            "Linked tool usage",
            "Claude",
            amount("184k", "$0.95"),
            184,
            Tone::Fine,
        ),
        task_spend(
            "FM3K-099",
            "Trim the onboarding copy",
            "Antigravity",
            amount("96k", "$0.22"),
            96,
            Tone::Fine,
        ),
        task_spend(
            "FM3K-093",
            "Add the export button",
            "Claude",
            amount("140k", "$0.70"),
            140,
            Tone::Fine,
        ),
    ]
}

impl SecretSource for FixtureSettings {
    fn secrets(&self) -> SecretBoard {
        self.secrets.borrow().clone()
    }
    fn end_access(&self, name: &str) {
        for secret in &mut self.secrets.borrow_mut().secrets {
            if secret.name == name {
                "not in use".clone_into(&mut secret.use_note);
            }
        }
    }
    fn add_secret(&self, name: &str, _: &str) -> Result<(), String> {
        orbist_trace::skip!("Preview saves only the display name");
        let mut board = self.secrets.borrow_mut();
        if board.secrets.iter().all(|secret| secret.name != name) {
            board.secrets.push(Secret {
                name: name.to_owned(),
                use_note: "not in use".to_owned(),
                protected: false,
            });
        }
        Ok(())
    }
    fn secret_value(&self, name: &str) -> Option<String> {
        self.secrets
            .borrow()
            .secrets
            .iter()
            .any(|secret| secret.name == name)
            .then(|| "fixture-value".to_owned())
    }
    fn check_keyring(&self) {
        self.secrets.borrow_mut().unlocked = true;
    }
    fn export_history(&self) -> Result<String, String> {
        orbist_trace::skip!("Fixture has no local vault");
        Err("Preview only".into())
    }
    fn check_secret(&self, _: &str) -> Result<(), String> {
        orbist_trace::skip!("Preview never launches children");
        Err("Preview only".into())
    }
    fn custom_endpoint(&self, _: &str, _: String) -> Result<(), String> {
        orbist_trace::skip!("Preview never transmits credentials");
        Err("Preview only".into())
    }
    fn delete_history(&self) {
        self.secrets.borrow_mut().reads.clear();
    }
}

impl IntegrationSource for FixtureSettings {
    fn integration_request(
        &self,
        _request: orbist_protocol::LocalRequest,
    ) -> Result<Option<String>, String> {
        orbist_trace::skip!("Preview cannot start host programs");
        Err(tr!("Connect on the host computer").to_owned())
    }
    fn integrations(&self) -> Vec<Integration> {
        self.integrations.borrow().clone()
    }
    fn set_action(&self, name: &str, action: &str, on: bool) {
        for integration in self.integrations.borrow_mut().iter_mut() {
            if integration.name == name {
                for entry in &mut integration.actions {
                    if entry.name == action {
                        entry.on = on;
                    }
                }
            }
        }
    }
    fn check_integration(&self, name: &str) {
        for integration in self.integrations.borrow_mut().iter_mut() {
            if integration.name == name {
                integration.healthy = true;
            }
        }
    }
    fn remove_integration(&self, name: &str) {
        self.integrations
            .borrow_mut()
            .retain(|integration| integration.name != name);
    }
    fn identity(&self) -> Identity {
        orbist_trace::skip!("Fixture identity projection with no saved integrations");
        Identity {
            name: "octo-example".to_owned(),
            email: "octo@example.com".to_owned(),
            signed_in_on: (2, 3),
            saved_integrations: None,
            notes: 12,
            google_content: "1.2 GB".to_owned(),
        }
    }
    fn forge(&self) -> crate::sources::ForgeBoard {
        orbist_trace::skip!("Fixture forge projection with no live sign-in");
        self.forge.borrow().clone()
    }
    fn set_paused(&self, name: &str, paused: bool) {
        for integration in self.integrations.borrow_mut().iter_mut() {
            if integration.name == name {
                integration.paused = paused;
            }
        }
    }
}

fn intelligence() -> IntelligenceBoard {
    orbist_trace::skip!("Builds static sample accounts");
    let account = |provider: &str,
                   name: &str,
                   plan: &str,
                   (used, expected): (u8, u8),
                   reset: Option<&str>,
                   machines: &[&str]| {
        Account {
            provider: provider.to_owned(),
            name: name.to_owned(),
            plan: plan.to_owned(),
            method: "Subscription".into(),
            version: "2".into(),
            holder: machines.first().map(|s| (*s).to_owned()),
            first_mate: false,
            used: Some(used),
            expected: Some(expected),
            reset: reset.map(str::to_owned),
            machines: owned(machines),
            active: false,
            paused: false,
        }
    };
    let mut accounts = vec![
        account(
            "Claude",
            "Personal",
            "Max 20x",
            (48, 44),
            Some("3h 10m"),
            &["this computer", "home-server"],
        ),
        account(
            "Codex",
            "Work",
            "Pro",
            (31, 52),
            Some("1d 4h"),
            &["this computer"],
        ),
        account(
            "Antigravity",
            "Personal",
            "AI Pro",
            (74, 40),
            Some("2d"),
            &["this computer"],
        ),
        account(
            "Cursor",
            "Pro",
            "Grok Build",
            (55, 55),
            Some("9d"),
            &["this computer"],
        ),
        account(
            "Pi",
            "OpenRouter",
            "credit $18",
            (22, 30),
            None,
            &["this computer"],
        ),
        account(
            "Claude",
            "Team seat",
            "Team",
            (63, 41),
            Some("5h 20m"),
            &["studio-mac"],
        ),
        account(
            "Codex",
            "Studio",
            "Plus",
            (12, 20),
            Some("3d"),
            &["studio-mac"],
        ),
    ];
    for (index, entry) in accounts.iter_mut().enumerate() {
        entry.active = index == 0 || index == 5;
        entry.paused = index == 4;
    }
    IntelligenceBoard {
        remote: false,
        starting: None,
        sign_ins: Vec::new(),
        provider_modes: accounts
            .iter()
            .map(|a| (a.provider.clone(), false))
            .collect(),
        accounts,
        as_of: "09:40".to_owned(),
        mate_model: "claude-sonnet-5-5".to_owned(),
        mate_account: "Claude · Personal".to_owned(),
    }
}

impl FixtureSettings {
    fn forge_sign_in(&self, request: &SignIn) -> bool {
        orbist_trace::skip!("Simulated forge sign-in never contacts a forge");
        let mut board = self.forge.borrow_mut();
        match request {
            SignIn::Forge { forge, existing } => {
                let signed = *existing;
                board.sign_ins = vec![orbist_protocol::AccountSignInView {
                    session: format!("{forge}-1"),
                    provider: forge.clone(),
                    account: if signed {
                        "octo-example".to_owned()
                    } else {
                        String::new()
                    },
                    state: if signed {
                        orbist_protocol::AccountSignInState::SignedIn
                    } else {
                        orbist_protocol::AccountSignInState::Waiting
                    },
                    url: (!signed).then(|| "https://github.com/login/device".to_owned()),
                    device_code: (!signed).then(|| "DEMO-1234".to_owned()),
                    needs_code: false,
                    detail: String::new(),
                    recovery: String::new(),
                    install: String::new(),
                    existing: !signed,
                    reason: String::new(),
                }];
                if signed {
                    board.connected = Some("octo-example".to_owned());
                }
            }
            SignIn::CancelForge(session) => {
                board.sign_ins.retain(|login| &login.session != session);
            }
            SignIn::Disconnect(_) => {
                board.connected = None;
                board.sign_ins.clear();
            }
            SignIn::Start { .. } | SignIn::Submit(..) | SignIn::Cancel(_) => return false,
        }
        true
    }
}

impl IntelligenceSource for FixtureSettings {
    fn account_sign_in(&self, request: SignIn) -> Result<(), String> {
        orbist_trace::skip!("Simulated sign-in never contacts a provider");
        if self.forge_sign_in(&request) {
            return Ok(());
        }
        let mut board = self.intelligence.borrow_mut();
        match request {
            SignIn::Start {
                provider,
                replace,
                device,
            } => {
                board
                    .sign_ins
                    .retain(|login| Some(&login.session) != replace.as_ref());
                board.starting = Some(provider.clone());
                let account = format!("{provider}-{}", board.sign_ins.len() + 1);
                let claude = provider == "claude";
                board.sign_ins.push(orbist_protocol::AccountSignInView {
                    session: account.clone(),
                    account,
                    needs_code: claude,
                    provider,
                    url: (device && !claude)
                        .then(|| "https://auth.openai.com/codex/device".to_owned()),
                    device_code: device.then(|| "DEMO-1234".to_owned()),
                    state: orbist_protocol::AccountSignInState::Waiting,
                    detail: String::new(),
                    recovery: "claude auth login --claudeai".to_owned(),
                    install: String::new(),
                    existing: false,
                    reason: if claude {
                        "link_missing".to_owned()
                    } else {
                        String::new()
                    },
                });
            }
            SignIn::Cancel(session) => board.sign_ins.retain(|login| login.session != session),
            SignIn::Submit(session, _) => {
                if let Some(login) = board
                    .sign_ins
                    .iter_mut()
                    .find(|login| login.session == session)
                {
                    login.needs_code = false;
                    login.state = orbist_protocol::AccountSignInState::SignedIn;
                }
            }
            SignIn::Forge { .. } | SignIn::CancelForge(_) | SignIn::Disconnect(_) => {}
        }
        Ok(())
    }
    fn intelligence(&self) -> IntelligenceBoard {
        self.intelligence.borrow().clone()
    }
    fn set_provider_mode(&self, provider: &str, one_active: bool) {
        orbist_trace::skip!("Updates the sample provider control");
        self.intelligence
            .borrow_mut()
            .provider_modes
            .insert(provider.to_owned(), one_active);
    }
    fn refresh_accounts(&self) {
        orbist_trace::skip!("Refresh delivers the fixture sign-in view");
        let mut board = self.intelligence.borrow_mut();
        board.starting = None;
        "just now".clone_into(&mut board.as_of);
    }
    fn change_account(&self, id: &str, change: AccountChange) {
        orbist_trace::skip!("Preview account edits stay in memory");
        let mut board = self.intelligence.borrow_mut();
        let Some(found) = board.accounts.iter().position(|account| account.id() == id) else {
            return;
        };
        match change {
            AccountChange::Activate => {
                let machine = board.accounts[found].machines.first().cloned();
                for account in &mut board.accounts {
                    if account.machines.first() == machine.as_ref() {
                        account.active = account.id() == id;
                    }
                }
            }
            AccountChange::Pause => {
                board.accounts[found].paused = !board.accounts[found].paused;
            }
            AccountChange::Disconnect => {
                board.accounts.remove(found);
            }
            AccountChange::FirstMate => id.clone_into(&mut board.mate_account),
        }
    }
}

impl PanelSource for FixtureSettings {
    fn panel_entries(&self) -> Vec<PanelEntry> {
        self.panels.borrow().clone()
    }
    fn cycle_panel(&self, name: &str) {
        cycle_panel(&mut self.panels.borrow_mut(), name);
    }
    fn move_panel(&self, name: &str, right: bool, bottom: bool) {
        move_panel(&mut self.panels.borrow_mut(), name, right, bottom);
    }
    fn remove_panel(&self, name: &str) {
        self.panels.borrow_mut().retain(|panel| panel.name != name);
    }
    fn reset_panels(&self) {
        *self.panels.borrow_mut() = default_panels();
    }
}

impl RunbookSource for FixtureSettings {
    fn runbooks(&self) -> Vec<Runbook> {
        self.runbooks.borrow().clone()
    }
    fn copy_runbook(&self, name: &str) {
        orbist_trace::skip!("Preview copies are confined to the fixture");
        let mut books = self.runbooks.borrow_mut();
        if let Some(mut book) = books.iter().find(|b| b.name == name).cloned() {
            book.yours = true;
            book.name = format!("My {name}");
            books.push(book);
        }
    }

    fn toggle_runbook(&self, name: &str) {
        for runbook in self.runbooks.borrow_mut().iter_mut() {
            if runbook.name == name {
                runbook.on = !runbook.on;
            }
        }
    }
    fn proposal(&self) -> Option<Vec<Fact>> {
        self.feedback.borrow().proposal()
    }
    fn approve_proposal(&self, wording: Option<&str>) {
        let rule = self
            .feedback
            .borrow()
            .proposal()
            .and_then(|rows| rows.into_iter().next());
        if let Some(rule) = rule {
            self.runbooks.borrow_mut().push(Runbook {
                name: wording.map_or(rule.value, str::to_owned),
                hint: "Added from your corrections".to_owned(),
                on: true,
                yours: true,
                icon: "book",
                experimental: false,
            });
            self.feedback.borrow_mut().dismissed = true;
        }
    }
    fn dismiss_proposal(&self) {
        self.feedback.borrow_mut().dismissed = true;
    }
}

impl AutomationSource for FixtureSettings {
    fn rules(&self) -> Vec<Rule> {
        self.rules.borrow().clone()
    }
    fn create_rule(&self) {
        orbist_trace::skip!("In-memory automation sample");
        let mut rules = self.rules.borrow_mut();
        if let Some(mut draft) = rules.first().cloned() {
            draft.name = "New automation".into();
            draft.approved = None;
            draft.what.clear();
            rules.push(draft);
        }
    }
    fn pause_rule(&self, index: usize, paused: bool) {
        orbist_trace::skip!("In-memory pause sample");
        if let Some(rule) = self.rules.borrow_mut().get_mut(index) {
            rule.paused = paused;
        }
    }
    fn pause_all(&self) {
        for rule in self.rules.borrow_mut().iter_mut() {
            rule.paused = true;
        }
    }
    fn resume_all(&self) {
        for rule in self.rules.borrow_mut().iter_mut() {
            rule.paused = false;
        }
    }
    fn approve(&self, index: usize, declared: &str) -> bool {
        let mut rules = self.rules.borrow_mut();
        let Some(rule) = rules.get_mut(index) else {
            return false;
        };
        let exact = rule.declared() == declared;
        if exact {
            rule.approved = Some(declared.to_owned());
            rule.paused = false;
        }
        exact
    }
    fn edit_rule(&self, index: usize, what: &str) {
        if let Some(rule) = self.rules.borrow_mut().get_mut(index) {
            what.clone_into(&mut rule.what);
        }
    }
    fn save_rule(&self, index: usize, draft: &RuleDraft) {
        if let Some(rule) = self.rules.borrow_mut().get_mut(index) {
            draft.when.clone_into(&mut rule.when);
            draft.what.clone_into(&mut rule.what);
            draft.only_if.clone_into(&mut rule.only_if);
            rule.minutes = draft.minutes;
        }
    }
    fn choose_rule(&self, index: usize, choice: &RuleChoice) {
        if let Some(rule) = self.rules.borrow_mut().get_mut(index) {
            match choice {
                RuleChoice::Frequency(frequency) => {
                    let time = rule.schedule().1.to_owned();
                    rule.when = format!("{frequency} at {time}");
                }
                RuleChoice::Zone(zone) => zone.clone_into(&mut rule.zone),
                RuleChoice::Project(project) => project.clone_into(&mut rule.project),
            }
        }
    }
    fn delete_rule(&self, index: usize) {
        let mut rules = self.rules.borrow_mut();
        if index < rules.len() {
            rules.remove(index);
        }
    }
    fn history(&self, index: usize) -> Vec<(String, String)> {
        match self.rules.borrow().get(index) {
            Some(rule) if rule.approved.is_some() => vec![
                ("Dec 14".to_owned(), "Ran, opened one card".to_owned()),
                ("Dec 13".to_owned(), "Skipped, nothing new".to_owned()),
            ],
            _ => Vec::new(),
        }
    }
    fn notes(&self, _: usize) -> String {
        "Your first mate keeps what it learned from earlier runs here.".to_owned()
    }
    fn processes(&self) -> Vec<Process> {
        self.processes.borrow().clone()
    }
    fn check_process(&self, name: &str) {
        for process in self.processes.borrow_mut().iter_mut() {
            if process.name == name {
                "checked just now".clone_into(&mut process.checked);
            }
        }
    }
    fn remove_process(&self, name: &str) {
        self.processes
            .borrow_mut()
            .retain(|process| process.name != name);
    }
    fn heavy_summary(&self) -> Option<HeavySummary> {
        orbist_trace::skip!("Read-only fixture heavy summary");
        self.heavy.borrow().clone()
    }
    fn background_service(&self) -> Option<BackgroundService> {
        orbist_trace::skip!("Read-only fixture background service report");
        self.background_service.borrow().clone()
    }
    fn restart_fsevents(&self, confirmed: bool) -> Result<String, String> {
        orbist_trace::skip!("Fixture macOS fseventsd restart simulation");
        if !confirmed {
            return Err("confirmation required".to_owned());
        }
        let mut service = self.background_service.borrow_mut();
        match service.as_mut() {
            Some(report) if report.supported => {
                report.authorized = Some(true);
                let outcome = "fseventsd restarted".to_owned();
                report.last_action = Some(outcome.clone());
                Ok(outcome)
            }
            _ => Err("fseventsd restart is unsupported on this computer".to_owned()),
        }
    }
}

type Step = (&'static str, &'static str, &'static str, bool);

fn turn(tokens: &str, share: u8, message: &str, calls: &[Step]) -> Turn {
    Turn {
        tokens: tokens.to_owned(),
        share,
        message: message.to_owned(),
        calls: calls
            .iter()
            .map(|&(tool, args, cost, failed)| Call {
                tool: tool.to_owned(),
                args: args.to_owned(),
                cost: cost.to_owned(),
                failed,
            })
            .collect(),
    }
}

fn trace(key: &str, provider: &str, model: &str, duration: &str, turns: Vec<Turn>) -> Trace {
    Trace {
        key: key.to_owned(),
        provider: provider.to_owned(),
        model: model.to_owned(),
        duration: duration.to_owned(),
        input: "41k".to_owned(),
        output: "9.8k".to_owned(),
        turns,
        done: None,
    }
}

fn traces() -> Vec<Trace> {
    let mut first = trace(
        "FM3K-112",
        "Codex",
        "gpt-5.5-codex",
        "14m 20s",
        vec![
            turn(
                "4.1k / 0.9k",
                20,
                "Read the task and the failing test",
                &[
                    ("read_file", "src/core/pi/modelRuntime.ts", "1.2k", false),
                    ("grep", "SessionFactory src/", "0.8k", false),
                ],
            ),
            turn(
                "9.6k / 2.4k",
                60,
                "Plan the change in three steps",
                &[
                    (
                        "edit_file",
                        "src/renderer/tasks/Row.tsx +18 -4",
                        "0.9k",
                        false,
                    ),
                    ("bash", "pnpm test row.test.ts · exit 1", "2.0k", true),
                ],
            ),
            turn(
                "7.0k / 1.7k",
                44,
                "Fix the failing assertion",
                &[
                    ("edit_file", "tests/row.test.ts +2 -2", "0.4k", false),
                    ("bash", "pnpm test row.test.ts · exit 0", "1.1k", false),
                ],
            ),
        ],
    );
    first.done = Some("Done · landed on the shelf".to_owned());
    let second = trace(
        "FM3K-108",
        "Claude",
        "claude-sonnet-5-5",
        "9m 02s",
        vec![turn("2.2k / 0.4k", 14, "Fix the failing assertion", &[])],
    );
    let mut all = vec![first, second];
    for (key, provider, model, duration) in [
        ("FM3K-097", "Cursor", "composer-2", "3m 41s"),
        ("FM3K-121", "Codex", "gpt-5.5-codex", "22m 10s"),
        ("FM3K-104", "Claude", "claude-sonnet-5-5", "6m 33s"),
        ("FM3K-099", "Antigravity", "gemini-3-pro", "4m 18s"),
        ("first mate", "Claude", "claude-opus", "1h 02m"),
    ] {
        all.push(trace(key, provider, model, duration, Vec::new()));
    }
    all
}

impl crate::sources::GeneralSource for FixtureSettings {
    fn general(&self) -> GeneralView {
        orbist_trace::skip!("Read only the preview preferences");
        self.general.borrow().clone()
    }
    fn set_general(&self, choice: GeneralChoice) -> Result<(), String> {
        orbist_trace::skip!("Preview changes stay in memory");
        let mut view = self.general.borrow_mut();
        match choice {
            GeneralChoice::StartAtLogin(on) => view.start_at_login.on = on,
            GeneralChoice::Notify(on) => view.notify.on = on,
            GeneralChoice::ShowInDock(_) => return Err(tr!("Mac only").to_owned()),
            GeneralChoice::KeepFiles(on) => view.keep_files = on,
            GeneralChoice::KeepDays(days) => view.keep_days = days,
        }
        Ok(())
    }
}

impl ObserveSource for FixtureSettings {
    fn build(&self) -> Build {
        self.build
    }
    fn observe_preference(&self) -> bool {
        true
    }
    fn traces(&self) -> Vec<Trace> {
        traces()
    }
}
