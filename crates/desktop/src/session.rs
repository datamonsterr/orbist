use std::collections::HashMap;

use crate::model::{Resume, Workspace};

#[derive(Clone, Debug, PartialEq, Eq, strum_macros::AsRefStr)]
#[strum(serialize_all = "snake_case")]
pub enum Overlay {
    Cards,
    Search,
    Settings,
    TaskDetail(String),
    Connect,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, strum_macros::AsRefStr)]
#[strum(serialize_all = "snake_case")]
pub enum Stage {
    #[default]
    Orbit,
    Board,
    Browser,
    Viewer(usize),
    Knowledge,
    Record(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, strum_macros::AsRefStr)]
#[strum(serialize_all = "snake_case")]
pub enum Panel {
    Batches,
    Activity,
    Tasks,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Focus {
    Composer,
    Crew(String),
    Overlay,
}

#[derive(Clone, Debug)]
struct Cycle {
    order: Vec<String>,
    index: usize,
}

pub const FIRST_RUN_CHOICES: usize = 3;

#[derive(Clone, Debug)]
pub struct Session {
    active: String,
    recent: Vec<String>,
    cycle: Option<Cycle>,
    overlay: Option<Overlay>,
    focus: Focus,
    return_focus: Focus,
    drafts: HashMap<String, String>,
    remembered_focus: HashMap<String, Focus>,
    first_run: bool,
    first_run_choice: usize,
    stage: Stage,
    stage_return: Focus,
    panel: Option<Panel>,
    panel_return: Focus,
    rails_collapsed: bool,
}

fn step(index: usize, delta: isize, length: usize) -> usize {
    if length == 0 {
        return 0;
    }
    let shift = delta.rem_euclid(length.cast_signed()).cast_unsigned();
    (index + shift) % length
}

impl Session {
    #[must_use]
    pub fn new(workspace: &dyn Workspace) -> Self {
        let mates = workspace.first_mates();
        let start = mates.get(1).or_else(|| mates.first());
        let active = start.map_or_else(String::new, |mate| mate.id.clone());
        let mut recent = vec![active.clone()];
        recent.extend(
            mates
                .iter()
                .map(|mate| mate.id.clone())
                .filter(|id| *id != active),
        );
        Self {
            active,
            recent,
            cycle: None,
            overlay: None,
            focus: Focus::Composer,
            return_focus: Focus::Composer,
            drafts: HashMap::new(),
            remembered_focus: HashMap::new(),
            first_run: workspace.needs_first_run(),
            first_run_choice: 0,
            stage: Stage::Orbit,
            stage_return: Focus::Composer,
            panel: None,
            panel_return: Focus::Composer,
            rails_collapsed: true,
        }
    }

    #[must_use]
    pub fn active(&self) -> &str {
        &self.active
    }

    #[must_use]
    pub fn recent(&self) -> &[String] {
        &self.recent
    }

    #[must_use]
    pub fn focus(&self) -> &Focus {
        &self.focus
    }

    #[must_use]
    pub fn overlay(&self) -> Option<&Overlay> {
        self.overlay.as_ref()
    }

    #[must_use]
    pub fn draft(&self) -> &str {
        self.drafts.get(&self.active).map_or("", String::as_str)
    }

    pub fn set_draft(&mut self, draft: String) {
        self.drafts.insert(self.active.clone(), draft);
    }

    pub fn open(&mut self, overlay: Overlay) {
        if self.overlay.is_none() {
            self.return_focus = self.focus.clone();
        }
        self.overlay = Some(overlay);
        self.focus = Focus::Overlay;
    }

    pub fn dismiss(&mut self) {
        if matches!(self.stage, Stage::Viewer(_)) {
            self.stage = Stage::Orbit;
            self.focus = if self.overlay.is_some() {
                Focus::Overlay
            } else {
                self.stage_return.clone()
            };
        } else if self.overlay.take().is_some() {
            self.focus = self.return_focus.clone();
        } else if self.stage != Stage::Orbit {
            self.stage = Stage::Orbit;
            self.focus = self.stage_return.clone();
        } else if self.panel.take().is_some() {
            self.rails_collapsed = true;
            self.focus = self.panel_return.clone();
        } else {
            self.focus = Focus::Composer;
        }
    }

    #[must_use]
    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    pub fn show_stage(&mut self, stage: Stage) {
        if self.overlay.is_some() && !matches!(stage, Stage::Viewer(_)) {
            self.overlay = None;
            self.focus = self.return_focus.clone();
        }
        if self.stage == Stage::Orbit {
            self.stage_return = self.focus.clone();
        }
        self.stage = stage;
        self.focus = Focus::Overlay;
    }

    #[must_use]
    pub fn panel(&self) -> Option<Panel> {
        self.panel
    }

    #[must_use]
    pub fn rails_collapsed(&self) -> bool {
        self.rails_collapsed
    }

    pub fn toggle_panel(&mut self, panel: Panel) {
        if self.panel == Some(panel) {
            self.panel = None;
            self.rails_collapsed = true;
            self.focus = self.panel_return.clone();
        } else {
            if self.panel.is_none() {
                self.panel_return = self.focus.clone();
            }
            self.panel = Some(panel);
            self.rails_collapsed = false;
        }
    }

    pub fn resume(&mut self, resume: Resume) {
        let known = |id: &String| self.recent.contains(id);
        let mut recent: Vec<String> = resume.recent.into_iter().filter(known).collect();
        let missing: Vec<String> = self
            .recent
            .iter()
            .filter(|id| !recent.contains(id))
            .cloned()
            .collect();
        recent.extend(missing);
        self.recent = recent;
        if self.recent.contains(&resume.active) {
            self.active = resume.active;
        }
        self.drafts.extend(resume.drafts);
    }

    pub fn repair_focus(&mut self, workspace: &dyn Workspace) {
        for mate in workspace.first_mates() {
            if !self.recent.contains(&mate.id) {
                self.recent.push(mate.id.clone());
            }
        }
        self.recent.retain(|id| workspace.first_mate(id).is_some());
        let Focus::Crew(key) = &self.focus else {
            return;
        };
        let present = workspace
            .first_mate(&self.active)
            .is_some_and(|mate| mate.crew.iter().any(|crew| crew.key == *key));
        if !present {
            self.focus = Focus::Composer;
        }
    }

    pub fn select_crew(&mut self, workspace: &dyn Workspace, delta: isize) {
        let Some(mate) = workspace.first_mate(&self.active) else {
            return;
        };
        let length = mate.crew.len();
        let current = match &self.focus {
            Focus::Crew(key) => mate.crew.iter().position(|crew| crew.key == *key),
            Focus::Composer | Focus::Overlay => None,
        };
        let index = match current {
            Some(index) => step(index, delta, length),
            None if delta < 0 => length.saturating_sub(1),
            None => 0,
        };
        if let Some(crew) = mate.crew.get(index) {
            self.overlay = None;
            self.focus = Focus::Crew(crew.key.clone());
        }
    }

    pub fn focus_composer(&mut self) {
        if self.overlay.is_none() {
            self.focus = Focus::Composer;
        }
    }

    pub fn open_selected_detail(&mut self) {
        if let Focus::Crew(key) = &self.focus {
            let key = key.clone();
            self.open(Overlay::TaskDetail(key));
        }
    }

    pub fn activate(&mut self, id: &str) {
        self.cycle = None;
        if self.recent.iter().any(|known| known == id) {
            self.show(id);
            self.promote();
        }
    }

    pub fn switch_recent(&mut self) {
        let cycle = self.cycle.get_or_insert_with(|| Cycle {
            order: self.recent.clone(),
            index: 0,
        });
        cycle.index = step(cycle.index, 1, cycle.order.len());
        if let Some(id) = cycle.order.get(cycle.index).cloned() {
            self.show(&id);
        }
    }

    pub fn end_switch(&mut self) {
        if self.cycle.take().is_some() {
            self.promote();
        }
    }

    fn show(&mut self, id: &str) {
        self.dismiss_overlay_only();
        if self.stage != Stage::Orbit {
            self.dismiss();
        }
        self.remembered_focus
            .insert(self.active.clone(), self.focus.clone());
        id.clone_into(&mut self.active);
        self.focus = self
            .remembered_focus
            .get(id)
            .cloned()
            .unwrap_or(Focus::Composer);
    }

    fn dismiss_overlay_only(&mut self) {
        if self.overlay.is_some() {
            self.dismiss();
        }
    }

    fn promote(&mut self) {
        let active = self.active.clone();
        self.recent.retain(|id| *id != active);
        self.recent.insert(0, active);
    }

    #[must_use]
    pub fn in_first_run(&self) -> bool {
        self.first_run
    }

    #[must_use]
    pub fn first_run_choice(&self) -> usize {
        self.first_run_choice
    }

    pub fn move_first_run_choice(&mut self, delta: isize) {
        self.first_run_choice = step(self.first_run_choice, delta, FIRST_RUN_CHOICES);
    }

    pub fn choose_first_run(&mut self, choice: usize) {
        self.first_run_choice = choice.min(FIRST_RUN_CHOICES - 1);
    }

    pub fn finish_first_run(&mut self) {
        self.first_run = false;
    }
}

impl Session {
    pub fn focus_crew(&mut self, key: &str) {
        if self.overlay.is_none() {
            self.focus = Focus::Crew(key.to_owned());
        }
    }
}
