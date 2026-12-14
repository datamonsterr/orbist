use std::path::PathBuf;

use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_engine::work;

use super::Home;
use super::prefs::ProjectMeta;
use crate::card::Fact;
use crate::flows::{
    Build, Configuration, Download, Enrollment, Placement, Project, Voice, Workload,
};
use crate::sources::{
    AccountChange, Amount, Appearance, AppearanceSource, AutomationSource, DeviceAction,
    DeviceBoard, DeviceSource, Identity, Integration, IntegrationSource, IntelligenceBoard,
    IntelligenceSource, ModelBoard, ModelSlot, ModelSource, ObserveSource, PanelEntry, PanelSource,
    Process, ProjectChange, ProjectSettings, ProjectSource, Rule, RuleChoice, RuleDraft, Runbook,
    RunbookSource, SecretBoard, SecretSource, Standby, Trace, UsageBoard, UsageSource, cycle_panel,
    default_panels, move_panel,
};

impl AppearanceSource for Home {
    fn appearance(&self) -> Appearance {
        self.prefs.borrow().appearance.clone()
    }

    fn set_appearance(&self, appearance: Appearance) {
        self.change(|prefs| prefs.appearance = appearance);
    }

    fn voice(&self) -> Voice {
        let prefs = self.prefs.borrow();
        Voice {
            download: Download::Ready,
            muted: prefs.muted,
            music: prefs.music,
            volume: prefs.volume,
        }
    }

    fn set_voice(&self, voice: Voice) {
        self.change(|prefs| {
            prefs.muted = voice.muted;
            prefs.music = voice.music;
            prefs.volume = voice.volume;
        });
    }
}

fn expand(folder: &str) -> PathBuf {
    match (folder.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(folder),
    }
}

impl Home {
    fn settings_of(&self, meta: &ProjectMeta) -> ProjectSettings {
        let folder = PathBuf::from(&meta.folder);
        let present = |name: &str| {
            if folder.join(name).is_file() {
                name.to_owned()
            } else {
                String::new()
            }
        };
        let repositories: &[&str] = if folder.join(".git").exists() {
            &[meta.folder.as_str()]
        } else {
            &[]
        };
        let mut project = Project::new(&meta.folder, &meta.goal, repositories);
        project.rename(&meta.name);
        for tag in &meta.tags {
            project.tag(tag);
        }
        let target = NavigationTarget::Project(ProjectId(meta.id));
        let waiting = work::tasks(&self.coordinator(), target).map_or(0, |tasks| tasks.len());
        ProjectSettings {
            project,
            instructions: present("AGENTS.md"),
            spec: present("docs/product.md"),
            delivery: meta.delivery,
            autonomy: meta.autonomy,
            priority: String::new(),
            waiting: u8::try_from(waiting).unwrap_or(u8::MAX),
            working: 0,
            rigor: meta.rigor,
            cost_limit: meta.cost_limit,
            runs_on: self.computer.clone(),
            accounts: 0,
            remote: String::new(),
            working_branch: String::new(),
            default_branch: String::new(),
            tag_notes: Vec::new(),
        }
    }

    fn register(&self, folder: &str, goal: &str) -> anyhow::Result<()> {
        let path = expand(folder).canonicalize()?;
        anyhow::ensure!(path.is_dir(), "{} is not a folder", path.display());
        let repositories: Vec<PathBuf> = path
            .join(".git")
            .exists()
            .then(|| path.clone())
            .into_iter()
            .collect();
        let id = {
            let mut home = self.coordinator();
            let id = work::register(&mut home, &path, &repositories)?;
            work::finish_setup(&mut home, id)?;
            work::create_project(&mut home, id, goal)
                .map_err(|refusal| anyhow::anyhow!("{refusal:?}"))?;
            id
        };
        let shown = path.to_string_lossy().into_owned();
        let name = path
            .file_name()
            .map_or_else(|| shown.clone(), |name| name.to_string_lossy().into_owned());
        self.change(|prefs| {
            if prefs.projects.iter().all(|known| known.id != id.0) {
                prefs.projects.push(ProjectMeta {
                    id: id.0,
                    folder: shown,
                    name,
                    goal: goal.to_owned(),
                    tags: Vec::new(),
                    delivery: 0,
                    autonomy: 1,
                    rigor: 1,
                    cost_limit: 0,
                });
            }
        });
        Ok(())
    }

    fn forget(&self, index: usize) -> anyhow::Result<()> {
        let Some(id) = self.prefs.borrow().projects.get(index).map(|meta| meta.id) else {
            return Ok(());
        };
        {
            let mut home = self.coordinator();
            let shown = work::removal_scope(&home, ProjectId(id))?;
            work::remove_project(&mut home, ProjectId(id), &shown)?;
        }
        self.change(|prefs| prefs.projects.retain(|meta| meta.id != id));
        Ok(())
    }

    fn edit_project(&self, index: usize, edit: impl FnOnce(&mut ProjectMeta)) {
        self.change(|prefs| {
            if let Some(meta) = prefs.projects.get_mut(index) {
                edit(meta);
            }
        });
    }
}

impl ProjectSource for Home {
    fn projects(&self) -> Vec<ProjectSettings> {
        let projects = self.prefs.borrow().projects.clone();
        projects.iter().map(|meta| self.settings_of(meta)).collect()
    }

    fn add_project(&self, folder: &str, goal: &str) {
        if let Err(error) = self.register(folder, goal) {
            eprintln!("Cannot add the project: {error:#}");
        }
    }

    fn set_delivery(&self, project: usize, delivery: usize) {
        self.edit_project(project, |meta| meta.delivery = delivery);
    }

    fn set_autonomy(&self, project: usize, autonomy: usize) {
        self.edit_project(project, |meta| meta.autonomy = autonomy);
    }

    fn change_project(&self, project: usize, change: &ProjectChange) {
        match change {
            ProjectChange::Rename(name) => {
                self.edit_project(project, |meta| name.clone_into(&mut meta.name));
            }
            ProjectChange::Tag(tag) => self.edit_project(project, |meta| {
                if !meta.tags.contains(tag) {
                    meta.tags.push(tag.clone());
                }
            }),
            ProjectChange::Rigor(rigor) => self.edit_project(project, |meta| meta.rigor = *rigor),
            ProjectChange::CostLimit(limit) => {
                self.edit_project(project, |meta| meta.cost_limit = *limit);
            }
            ProjectChange::Remove => {
                if let Err(error) = self.forget(project) {
                    eprintln!("Cannot remove the project: {error:#}");
                }
            }
        }
    }

    fn projects_home(&self) -> String {
        "~".to_owned()
    }

    fn task_key(&self) -> String {
        self.prefs.borrow().task_key.clone()
    }

    fn set_task_key(&self, key: &str) {
        self.change(|prefs| key.clone_into(&mut prefs.task_key));
    }
}

impl PanelSource for Home {
    fn panel_entries(&self) -> Vec<PanelEntry> {
        self.prefs.borrow().panels.clone()
    }

    fn cycle_panel(&self, name: &str) {
        self.change(|prefs| cycle_panel(&mut prefs.panels, name));
    }

    fn move_panel(&self, name: &str, right: bool, bottom: bool) {
        self.change(|prefs| move_panel(&mut prefs.panels, name, right, bottom));
    }

    fn remove_panel(&self, name: &str) {
        self.change(|prefs| prefs.panels.retain(|panel| panel.name != name));
    }

    fn reset_panels(&self) {
        self.change(|prefs| prefs.panels = default_panels());
    }
}

impl DeviceSource for Home {
    fn devices(&self) -> DeviceBoard {
        DeviceBoard {
            devices: Vec::new(),
            standby: Standby {
                active: self.computer.clone(),
                checkpoint: String::new(),
                gap: None,
                witness: None,
                election: None,
                remedy: None,
            },
            placement: Placement {
                recommended: Workload::Balanced,
                chosen: None,
            },
            configuration: Configuration::machine_default(&self.computer),
            enrollment: None,
            moving: None,
            refusals: Vec::new(),
            mates: Vec::new(),
            update: None,
            connections: Vec::new(),
            tailscale: None,
            phone_link: String::new(),
        }
    }

    fn set_preset(&self, _preset: Workload) {}
    fn set_enrollment(&self, _enrollment: Option<Enrollment>) {}
    fn retry_move(&self) {}
    fn device_action(&self, _name: &str, _action: DeviceAction) {}
    fn end_connection(&self, _address: &str) {}
}

impl ModelSource for Home {
    fn models(&self) -> ModelBoard {
        ModelBoard {
            levels: Vec::new(),
            decisions: String::new(),
            decisions_uses: String::new(),
            web_search: String::new(),
            image: String::new(),
            routing_mode: 0,
            compare: String::new(),
            tasks: Vec::new(),
            ask_above: String::new(),
            summarize: 0,
            reporting: false,
            skills: String::new(),
            route: Vec::new(),
        }
    }

    fn set_routing_mode(&self, _mode: usize) {}
    fn set_model(&self, _slot: ModelSlot, _model: &str) {}
    fn set_reasoning(&self, _slot: ModelSlot, _reasoning: usize) {}
    fn set_summarize(&self, _choice: usize) {}
    fn set_reporting(&self, _on: bool) {}
}

fn nothing() -> Amount {
    Amount {
        tokens: "0".to_owned(),
        cost: "0".to_owned(),
    }
}

impl UsageSource for Home {
    fn usage(&self, days: u16, _work: usize) -> UsageBoard {
        UsageBoard {
            days,
            total: nothing(),
            per_day: nothing(),
            per_task: nothing(),
            daily: Vec::new(),
            work: Vec::new(),
            models: Vec::new(),
            recent: Vec::new(),
            shortages: Vec::new(),
        }
    }

    fn works(&self) -> Vec<String> {
        Vec::new()
    }
}

impl SecretSource for Home {
    fn secrets(&self) -> SecretBoard {
        SecretBoard {
            keyring: String::new(),
            unlocked: false,
            secrets: Vec::new(),
            sites: Vec::new(),
            reads: Vec::new(),
        }
    }

    fn end_access(&self, _name: &str) {}
    fn add_secret(&self, _name: &str, _value: &str) {}
    fn secret_value(&self, _name: &str) -> Option<String> {
        None
    }
    fn check_keyring(&self) {}
    fn delete_history(&self) {}
}

impl IntegrationSource for Home {
    fn integrations(&self) -> Vec<Integration> {
        Vec::new()
    }

    fn set_paused(&self, _name: &str, _paused: bool) {}
    fn set_action(&self, _name: &str, _action: &str, _on: bool) {}
    fn check_integration(&self, _name: &str) {}
    fn remove_integration(&self, _name: &str) {}

    fn identity(&self) -> Identity {
        Identity {
            name: String::new(),
            email: String::new(),
            signed_in_on: (0, 0),
            notes: 0,
            google_content: String::new(),
        }
    }
}

impl IntelligenceSource for Home {
    fn intelligence(&self) -> IntelligenceBoard {
        IntelligenceBoard {
            accounts: Vec::new(),
            as_of: String::new(),
            mate_model: String::new(),
            mate_account: String::new(),
        }
    }

    fn refresh_accounts(&self) {}
    fn change_account(&self, _id: &str, _change: AccountChange) {}
}

impl RunbookSource for Home {
    fn runbooks(&self) -> Vec<Runbook> {
        Vec::new()
    }

    fn toggle_runbook(&self, _name: &str) {}
    fn proposal(&self) -> Option<Vec<Fact>> {
        None
    }
    fn approve_proposal(&self, _wording: Option<&str>) {}
    fn dismiss_proposal(&self) {}
}

impl AutomationSource for Home {
    fn rules(&self) -> Vec<Rule> {
        Vec::new()
    }

    fn pause_all(&self) {
        self.change(|prefs| prefs.paused = true);
    }

    fn resume_all(&self) {
        self.change(|prefs| prefs.paused = false);
    }

    fn approve(&self, _rule: usize, _declared: &str) -> bool {
        false
    }
    fn edit_rule(&self, _rule: usize, _what: &str) {}
    fn save_rule(&self, _rule: usize, _draft: &RuleDraft) {}
    fn choose_rule(&self, _rule: usize, _choice: &RuleChoice) {}
    fn delete_rule(&self, _rule: usize) {}
    fn history(&self, _rule: usize) -> Vec<(String, String)> {
        Vec::new()
    }
    fn notes(&self, _rule: usize) -> String {
        String::new()
    }
    fn processes(&self) -> Vec<Process> {
        Vec::new()
    }
    fn check_process(&self, _name: &str) {}
    fn remove_process(&self, _name: &str) {}
}

impl ObserveSource for Home {
    fn build(&self) -> Build {
        if cfg!(debug_assertions) {
            Build::Development
        } else {
            Build::Normal
        }
    }

    fn observe_preference(&self) -> bool {
        false
    }

    fn traces(&self) -> Vec<Trace> {
        Vec::new()
    }
}
