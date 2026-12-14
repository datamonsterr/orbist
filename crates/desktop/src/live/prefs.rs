use serde::{Deserialize, Serialize};

use crate::sources::{Appearance, PanelEntry, default_panels};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub card: String,
    pub update: String,
    pub answer: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectMeta {
    pub id: u64,
    pub folder: String,
    pub name: String,
    pub goal: String,
    pub tags: Vec<String>,
    pub delivery: usize,
    pub autonomy: usize,
    pub rigor: usize,
    pub cost_limit: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Prefs {
    pub first_run_done: bool,
    pub recent: Vec<String>,
    pub projects: Vec<ProjectMeta>,
    pub appearance: Appearance,
    pub muted: bool,
    pub music: bool,
    pub volume: u8,
    pub panels: Vec<PanelEntry>,
    pub task_key: String,
    pub paused: bool,
    pub decisions: Vec<Decision>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            first_run_done: false,
            recent: Vec::new(),
            projects: Vec::new(),
            appearance: Appearance {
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
            },
            muted: false,
            music: false,
            volume: 60,
            panels: default_panels(),
            task_key: "ORB".to_owned(),
            paused: false,
            decisions: Vec::new(),
        }
    }
}
