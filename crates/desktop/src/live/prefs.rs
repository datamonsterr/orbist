use serde::{Deserialize, Serialize};

use crate::sources::{Appearance, PanelEntry, default_panels};

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Prefs {
    pub first_run_done: bool,
    pub updates: crate::updates::Preferences,
    pub recent: Vec<String>,
    pub appearance: Appearance,
    pub muted: bool,
    pub music: bool,
    pub volume: u8,
    pub panels: Vec<PanelEntry>,
    pub task_key: String,
    pub paused: bool,
    pub routing_mode: usize,
    pub summarize: usize,
    pub reporting: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        orbist_trace::skip!("Default local preferences contain no user actions");
        Self {
            first_run_done: false,
            updates: crate::updates::Preferences::default(),
            recent: Vec::new(),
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
            routing_mode: 0,
            summarize: 0,
            reporting: false,
        }
    }
}
