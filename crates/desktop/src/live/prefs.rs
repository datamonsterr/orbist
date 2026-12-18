use serde::{Deserialize, Serialize};

use crate::sources::{Appearance, PanelEntry, default_panels};

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Prefs {
    pub keymap: crate::keys::Keymap,
    pub first_run_done: bool,
    pub updates: crate::updates::Preferences,
    pub recent: Vec<String>,
    pub appearance: Appearance,
    pub muted: bool,
    pub music: bool,
    pub volume: u8,
    pub panels: Vec<PanelEntry>,
    pub projects_home: String,
    pub task_key: String,
    pub paused: bool,
    pub routing_mode: usize,
    pub summarize: usize,
    pub reporting: bool,
    pub observe: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        orbist_trace::skip!("Default local preferences contain no user actions");
        Self {
            keymap: crate::keys::Keymap::default(),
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
            projects_home: "~".into(),
            task_key: "ORB".to_owned(),
            paused: false,
            routing_mode: 0,
            summarize: 0,
            reporting: false,
            observe: crate::flows::current_build() != crate::flows::Build::Normal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Prefs;
    use crate::keys::Command;

    #[test]
    fn older_preferences_keep_unrelated_settings() -> serde_json::Result<()> {
        let old: Prefs = serde_json::from_str(r#"{"volume":21}"#)?;
        assert_eq!(old.volume, 21);
        assert!(!old.keymap.changed(Command::Search));
        let saved: Prefs = serde_json::from_str(
            r#"{"volume":22,"keymap":{"Future":null,"Search":"alt-y","Board":null,"Cards":42}}"#,
        )?;
        assert_eq!(saved.volume, 22);
        assert_eq!(
            saved.keymap.keystroke(Command::Search).as_deref(),
            Some("alt-y")
        );
        assert_eq!(saved.keymap.keystroke(Command::Board), None);
        assert!(!saved.keymap.changed(Command::Cards));
        Ok(())
    }
}
