const APPLE: bool = cfg!(target_os = "macos");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Search,
    Cards,
    Settings,
    SwitchFirstMate,
    PreviousCrew,
    NextCrew,
    Open,
    Dismiss,
}

impl Command {
    pub const ALL: [Self; 8] = [
        Self::Search,
        Self::Cards,
        Self::Settings,
        Self::SwitchFirstMate,
        Self::PreviousCrew,
        Self::NextCrew,
        Self::Open,
        Self::Dismiss,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Search => "Search",
            Self::Cards => "Open cards",
            Self::Settings => "Settings",
            Self::SwitchFirstMate => "Switch first mate",
            Self::PreviousCrew => "Previous crewmate",
            Self::NextCrew => "Next crewmate",
            Self::Open => "Open",
            Self::Dismiss => "Close",
        }
    }

    #[must_use]
    pub const fn keystroke(self) -> &'static str {
        match self {
            Self::Search if APPLE => "cmd-k",
            Self::Search => "ctrl-k",
            Self::Cards if APPLE => "cmd-j",
            Self::Cards => "ctrl-j",
            Self::Settings if APPLE => "cmd-,",
            Self::Settings => "ctrl-,",
            Self::SwitchFirstMate => "ctrl-tab",
            Self::PreviousCrew => "alt-left",
            Self::NextCrew => "alt-right",
            Self::Open => "enter",
            Self::Dismiss => "escape",
        }
    }

    #[must_use]
    pub fn keycap(self) -> String {
        let primary = if APPLE { "⌘" } else { "Ctrl+" };
        match self {
            Self::Search => format!("{primary}K"),
            Self::Cards => format!("{primary}J"),
            Self::Settings => format!("{primary},"),
            Self::SwitchFirstMate => "Ctrl+Tab".to_owned(),
            Self::PreviousCrew => "Alt+←".to_owned(),
            Self::NextCrew => "Alt+→".to_owned(),
            Self::Open => "⏎".to_owned(),
            Self::Dismiss => "Esc".to_owned(),
        }
    }

    #[must_use]
    pub fn accessible_label(self) -> String {
        labelled(self.name(), &self.keycap())
    }
}

#[must_use]
pub fn labelled(name: &str, keycap: &str) -> String {
    format!("{name}, {keycap}")
}
