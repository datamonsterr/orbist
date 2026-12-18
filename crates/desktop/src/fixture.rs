use crate::card::{Card, StepState};
use crate::cases::crew_card;
use crate::fixture_settings::FixtureSettings;
use crate::model::{
    CrewState, Crewmate, Event, FirstMate, PlanStep, PodSize, Provider, Quota, ServiceNotice,
    Speaker, StoreRecovery, Turn, Workspace,
};
use crate::settings::{Control, SettingsRow, SettingsSection};
use crate::sources::SettingsSources;

pub struct FixtureWorkspace {
    first_mates: Vec<FirstMate>,
    quotas: Vec<Quota>,
    settings: Vec<SettingsSection>,
    needs_first_run: bool,
    pub(crate) desktop_key: Option<String>,
    service: Option<ServiceNotice>,
    store_recovery: Option<StoreRecovery>,
    deck: Option<Vec<Card>>,
    pub recovery: Option<orbist_protocol::RecoveryView>,
    pub settings_data: FixtureSettings,
}

struct Sample {
    key: &'static str,
    title: &'static str,
    provider: Provider,
    state: CrewState,
    size: PodSize,
    note: &'static str,
    machine: &'static str,
    elapsed: &'static str,
    files: &'static str,
    steps: (u8, u8),
}

impl Sample {
    fn build(&self) -> Crewmate {
        orbist_trace::skip!("Builds fixture Crewmate from static sample data");
        let steps = (0..self.steps.1)
            .map(|index| PlanStep {
                id: format!("{}-{}", self.key, index + 1),
                title: format!("Step {}", index + 1),
                state: StepState::in_plan(index, self.steps.0, self.state == CrewState::Landed),
                parents: Vec::new(),
            })
            .collect();
        Crewmate {
            key: self.key.to_owned(),
            title: self.title.to_owned(),
            provider: self.provider,
            state: self.state,
            size: self.size,
            note: self.note.to_owned(),
            machine: self.machine.to_owned(),
            elapsed: self.elapsed.to_owned(),
            files: self.files.to_owned(),
            steps_done: self.steps.0,
            steps_total: self.steps.1,
            steps,
            dependencies: Vec::new(),
            copy_path: None,
        }
    }
}

const ORBIST_CREW: [Sample; 4] = [
    Sample {
        key: "ORB-24",
        title: "Choose pairing scope",
        provider: Provider::Antigravity,
        state: CrewState::Asking,
        size: PodSize::Medium,
        note: "The first-run flow needs a scope decision before implementation starts.",
        machine: "Studio",
        elapsed: "11 min",
        files: "3 files",
        steps: (1, 3),
    },
    Sample {
        key: "ORB-26",
        title: "Verify checkpoint replay",
        provider: Provider::Codex,
        state: CrewState::Working,
        size: PodSize::ExtraLarge,
        note: "Replaying acknowledged requests and approvals through a coordinator restart. Four of six checks have passed.",
        machine: "Build host",
        elapsed: "8 min",
        files: "7 files",
        steps: (4, 6),
    },
    Sample {
        key: "ORB-27",
        title: "Audit device grants",
        provider: Provider::Claude,
        state: CrewState::Queued,
        size: PodSize::Medium,
        note: "Ready to start after the checkpoint replay frees a build slot.",
        machine: "Awaiting placement",
        elapsed: "—",
        files: "—",
        steps: (0, 3),
    },
    Sample {
        key: "ORB-22",
        title: "Restore tab history",
        provider: Provider::Pi,
        state: CrewState::Landed,
        size: PodSize::Small,
        note: "Saved conversations reopen in the same project after a restart. Three targeted checks passed.",
        machine: "Studio",
        elapsed: "4 min",
        files: "2 files",
        steps: (3, 3),
    },
];

const FIELDNOTES_CREW: [Sample; 3] = [
    Sample {
        key: "FLD-12",
        title: "Index field notes",
        provider: Provider::Claude,
        state: CrewState::Working,
        size: PodSize::Large,
        note: "Building a local search index from 48 Markdown notes in the project folder.",
        machine: "Build host",
        elapsed: "6 min",
        files: "48 files",
        steps: (2, 3),
    },
    Sample {
        key: "FLD-13",
        title: "Read trail glossary",
        provider: Provider::Codex,
        state: CrewState::Failed,
        size: PodSize::Medium,
        note: "The reference folder is unavailable. The draft stays in the workspace while the folder is restored.",
        machine: "Studio",
        elapsed: "2 min",
        files: "1 file",
        steps: (1, 3),
    },
    Sample {
        key: "FLD-10",
        title: "Sketch note template",
        provider: Provider::Pi,
        state: CrewState::Landed,
        size: PodSize::Small,
        note: "The template is ready for review in templates/site-visit.md.",
        machine: "Studio",
        elapsed: "3 min",
        files: "1 file",
        steps: (3, 3),
    },
];

const BOARD_FAILURE: Sample = Sample {
    key: "ORB-25",
    title: "Release-contract checks",
    provider: Provider::Cursor,
    state: CrewState::Failed,
    size: PodSize::Large,
    note: "The release contract rejected the manifest.",
    machine: "Build host",
    elapsed: "14 min",
    files: "9 files",
    steps: (3, 7),
};

const BOARD_BLOCKED: Sample = Sample {
    key: "ORB-28",
    title: "Publish release summary",
    provider: Provider::Grok,
    state: CrewState::Blocked,
    size: PodSize::Small,
    note: "Waiting on ORB-26",
    machine: "Awaiting placement",
    elapsed: "—",
    files: "—",
    steps: (0, 2),
};

fn turn(speaker: Speaker, text: &str) -> Turn {
    Turn {
        speaker,
        text: text.to_owned(),
    }
}

fn mates() -> Vec<FirstMate> {
    orbist_trace::skip!("Builds sample fixture first mates without mutating state");
    let crew = |samples: &[Sample]| samples.iter().map(Sample::build).collect();
    vec![
        FirstMate {
            appearance: None,
            id: "global".to_owned(),
            name: "Global".to_owned(),
            folder: None,
            branch: None,
            purpose: "Across authorized projects".to_owned(),
            crew: Vec::new(),
            history: vec![
                turn(
                    Speaker::Captain,
                    "What needs my attention across both projects?",
                ),
                turn(
                    Speaker::FirstMate,
                    "Orbist is waiting on the pairing scope. Fieldnotes is indexing the field notes while its glossary source is unavailable.",
                ),
            ],
            recalled: Vec::new(),
        },
        FirstMate {
            appearance: Some([0, 0]),
            id: "orbist".to_owned(),
            name: "Orbist".to_owned(),
            folder: Some("~/work/orbist".to_owned()),
            branch: Some("main".to_owned()),
            purpose: "Build a local-first workspace for delegated work".to_owned(),
            crew: crew(&ORBIST_CREW),
            history: vec![
                turn(
                    Speaker::Captain,
                    "Keep first-run pairing small. Check what continuous operation would require.",
                ),
                turn(
                    Speaker::FirstMate,
                    "Antigravity mapped the pairing tradeoff. Codex is replaying checkpoints on the build host. The pairing scope is ready for your decision.",
                ),
            ],
            recalled: Vec::new(),
        },
        FirstMate {
            appearance: Some([1, 1]),
            id: "fieldnotes".to_owned(),
            name: "Fieldnotes".to_owned(),
            folder: Some("~/work/fieldnotes".to_owned()),
            branch: None,
            purpose: "Make field research searchable".to_owned(),
            crew: crew(&FIELDNOTES_CREW),
            history: vec![
                turn(
                    Speaker::Captain,
                    "Make the field notes searchable. Keep everything in the folder.",
                ),
                turn(
                    Speaker::FirstMate,
                    "Claude is indexing 48 local notes. Pi landed a site-visit template. This folder has no Git repository.",
                ),
            ],
            recalled: Vec::new(),
        },
    ]
}

fn row(icon: &'static str, label: &str, control: Control) -> SettingsRow {
    SettingsRow {
        icon,
        label: label.to_owned(),
        hint: None,
        keycap: None,
        control,
    }
}

fn hinted(icon: &'static str, label: &str, hint: &str, control: Control) -> SettingsRow {
    SettingsRow {
        hint: Some(hint.to_owned()),
        ..row(icon, label, control)
    }
}

fn link(action: &str, value: Option<&str>) -> Control {
    Control::Link {
        action: action.to_owned(),
        value: value.map(str::to_owned),
    }
}

fn segmented(options: &[&str], picked: usize) -> Control {
    Control::Segmented {
        options: options.iter().map(|option| (*option).to_owned()).collect(),
        picked,
    }
}

fn section(name: &str, rows: Vec<SettingsRow>) -> SettingsSection {
    SettingsSection {
        name: name.to_owned(),
        rows,
    }
}

fn everyday() -> SettingsSection {
    orbist_trace::skip!("Fixture excludes live dictation controls");
    section(
        "Everyday",
        vec![
            row("power", "Start at login", Control::Switch(true)),
            row(
                "bell",
                "Notify me when my first mate needs me",
                Control::Switch(true),
            ),
            hinted(
                "monitor",
                "Show in dock",
                "Mac only",
                Control::Switch(false),
            ),
        ],
    )
}

fn general() -> Vec<SettingsSection> {
    orbist_trace::skip!("Static General settings fixture for visual tests");
    let value = |text: &str| Control::Value(text.to_owned());
    let button = |action: &str| Control::Button {
        action: action.to_owned(),
        danger: true,
    };
    vec![
        everyday(),
        section(
            "Crew",
            vec![
                row("zap", "Crew actions", link("Edit", None)),
                row("hook", "Hooks", link("Edit", None)),
                row("terminal", "Stop command", link("Set", Some("none"))),
                row("panels", "Your panels", link("Panels", None)),
            ],
        ),
        section(
            "Working files",
            vec![
                row(
                    "projects",
                    "Keep a closed task's working files",
                    Control::Switch(true),
                ),
                row(
                    "clock",
                    "How long to keep working files",
                    segmented(&["1 day", "7 days", "30 days"], 1),
                ),
            ],
        ),
        section(
            "Claude Code policy",
            vec![
                hinted(
                    "claude",
                    "Claude crewmates",
                    "Claude Code's reviewer checks each action",
                    value("Auto mode"),
                ),
                hinted(
                    "claude",
                    "Claude first mate",
                    "Its tools are refused; choose a model that is not Claude",
                    value("Stopped"),
                ),
            ],
        ),
        section(
            "Sharing",
            vec![
                hinted(
                    "pulse",
                    "Diagnostics",
                    "Crash and error reports, never your work",
                    Control::Switch(true),
                ),
                row("heart", "Contribution", Control::Switch(false)),
                row(
                    "doc",
                    "What would leave this computer",
                    link("Show", Some("3 sent")),
                ),
                hinted(
                    "globe",
                    "Website sign-ins",
                    "Kept in Secrets",
                    link("Secrets", None),
                ),
            ],
        ),
        section(
            "Version",
            vec![
                row("tag", "Orbist", link("Release notes", Some("0.8.19"))),
                row(
                    "automation",
                    "Update channel",
                    segmented(&["Stable", "Nightly"], 0),
                ),
            ],
        ),
        section(
            "Start over",
            vec![
                row("trash", "Purge task data", button("Purge")),
                row("trash", "Delete all local data", button("Delete")),
            ],
        ),
    ]
}

impl FixtureWorkspace {
    #[must_use]
    pub fn sample() -> Self {
        orbist_trace::skip!("Builds an in-memory fixture workspace without runtime transitions");
        let quota = |provider, used_percent| Quota {
            provider,
            used_percent: Some(used_percent),
        };
        Self {
            first_mates: mates(),
            quotas: vec![
                quota(Provider::Claude, 62),
                quota(Provider::Codex, 35),
                quota(Provider::Antigravity, 88),
            ],
            settings: general(),
            needs_first_run: false,
            desktop_key: None,
            service: None,
            store_recovery: None,
            recovery: None,
            deck: None,
            settings_data: FixtureSettings::default(),
        }
    }

    #[must_use]
    pub fn every_state() -> Self {
        orbist_trace::skip!("Builds fixture workspace covering every crew state");
        let mut workspace = Self::sample();
        if let Some(orbist) = workspace
            .first_mates
            .iter_mut()
            .find(|mate| mate.id == "orbist")
        {
            orbist.crew.push(BOARD_FAILURE.build());
            orbist.crew.push(BOARD_BLOCKED.build());
        }
        workspace
    }

    #[must_use]
    pub fn with_cards(cards: Vec<Card>) -> Self {
        Self {
            deck: Some(cards),
            ..Self::every_state()
        }
    }

    #[must_use]
    pub fn with_service(self, service: ServiceNotice) -> Self {
        Self {
            service: Some(service),
            ..self
        }
    }

    #[must_use]
    pub fn with_store_recovery(self, recovery: StoreRecovery) -> Self {
        orbist_trace::skip!("Fixture builder for the store recovery screen");
        Self {
            store_recovery: Some(recovery),
            ..self
        }
    }

    #[must_use]
    pub fn with_heavy(self, heavy: crate::sources::HeavySummary) -> Self {
        orbist_trace::skip!("Fixture builder for heavy task summary display");
        *self.settings_data.heavy.borrow_mut() = Some(heavy);
        self
    }

    #[must_use]
    pub fn with_background_service(self, service: crate::sources::BackgroundService) -> Self {
        orbist_trace::skip!("Fixture builder for macOS background service reporting");
        *self.settings_data.background_service.borrow_mut() = Some(service);
        self
    }

    #[must_use]
    pub fn greeting() -> Self {
        let mut workspace = Self::sample();
        for mate in &mut workspace.first_mates {
            mate.crew.clear();
            mate.history.clear();
        }
        workspace
    }

    pub fn crew_mut(&mut self, id: &str) -> Option<&mut Vec<Crewmate>> {
        self.first_mates
            .iter_mut()
            .find(|mate| mate.id == id)
            .map(|mate| &mut mate.crew)
    }

    #[must_use]
    pub fn managed() -> Self {
        crate::fixture_cloud::seeded()
            .map_or_else(|_| Self::sample(), |ledger| Self::managed_with(&ledger))
    }

    #[must_use]
    pub fn managed_with(ledger: &orbist_cloud::Ledger) -> Self {
        let workspace = Self::with_ledger(ledger);
        crate::fixture_cloud::managed(
            &mut workspace.settings_data.cloud.borrow_mut(),
            &workspace.settings_data.managed_usage.borrow(),
        );
        workspace
    }

    #[must_use]
    pub fn with_ledger(ledger: &orbist_cloud::Ledger) -> Self {
        let workspace = Self::sample();
        workspace
            .settings_data
            .managed_usage
            .replace(crate::fixture_cloud::ledger_usage(ledger));
        workspace
    }

    #[must_use]
    pub fn first_run_reference() -> Self {
        let mut workspace = Self::first_run();
        workspace.settings_data.reference = true;
        workspace
    }

    #[must_use]
    pub fn first_run() -> Self {
        Self {
            needs_first_run: true,
            ..Self::sample()
        }
    }
}

impl Workspace for FixtureWorkspace {
    fn recovery(&self, key: &str) -> Option<&orbist_protocol::RecoveryView> {
        self.recovery.as_ref().filter(|_| key == "ORB-26")
    }

    fn service(&self) -> Option<ServiceNotice> {
        self.service.clone()
    }

    fn store_recovery(&self) -> Option<StoreRecovery> {
        orbist_trace::skip!("Reads fixture store recovery state without mutating data");
        self.store_recovery.clone()
    }

    fn knowledge_used(&self, _key: &str) -> usize {
        2
    }

    fn save_artifact(&self, _mate: &str, name: &str) -> Result<std::path::PathBuf, String> {
        Ok(std::path::Path::new("Downloads").join(name))
    }

    fn activity(&self, mate: &str) -> Vec<Event> {
        if mate != "orbist" {
            return Vec::new();
        }
        [
            ("ORB-22", "landed, ready to review", "2h", CrewState::Landed),
            ("ORB-26", "started step 5 of 9", "41m", CrewState::Working),
            ("ORB-24", "asked a question", "9m", CrewState::Asking),
        ]
        .map(|(key, text, age, state)| Event {
            key: key.to_owned(),
            text: text.to_owned(),
            age: age.to_owned(),
            state,
        })
        .to_vec()
    }

    fn task_tags(&self, key: &str) -> Vec<String> {
        let tag = match key {
            "ORB-24" | "FLD-10" => "ui",
            "ORB-26" | "FLD-12" => "infra",
            "ORB-27" => "ios",
            "ORB-22" => "release",
            _ => return Vec::new(),
        };
        vec![tag.to_owned()]
    }

    fn picture_details(&self, name: &str) -> Option<String> {
        (name == "widget.png").then(|| "1600 × 1000 · 184 KB".to_owned())
    }

    fn first_mates(&self) -> &[FirstMate] {
        &self.first_mates
    }

    fn quotas(&self) -> &[Quota] {
        &self.quotas
    }

    fn computer(&self) -> &'static str {
        "this computer"
    }

    fn desktop_key(&self) -> Option<String> {
        self.desktop_key.clone()
    }

    fn needs_first_run(&self) -> bool {
        self.needs_first_run
    }

    fn general_settings(&self) -> &[SettingsSection] {
        &self.settings
    }

    fn sources(&self) -> &dyn SettingsSources {
        &self.settings_data
    }

    fn deck(&self, id: &str) -> Vec<Card> {
        self.deck
            .clone()
            .unwrap_or_else(|| self.cards(id).into_iter().map(crew_card).collect())
    }
}
