#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Open,
    PauseAll,
    ResumeAll,
    Quit,
}

impl TrayAction {
    pub const ALL: [Self; 3] = [Self::Open, Self::PauseAll, Self::Quit];

    #[must_use]
    pub fn automation(paused: bool) -> Self {
        orbist_trace::skip!("Choose the tray command from the service pause flag");
        if paused {
            Self::ResumeAll
        } else {
            Self::PauseAll
        }
    }

    #[must_use]
    pub fn id(self) -> &'static str {
        orbist_trace::skip!("Static tray command metadata");
        match self {
            Self::Open => "open",
            Self::PauseAll => "pause-all",
            Self::ResumeAll => "resume-all",
            Self::Quit => "quit",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        orbist_trace::skip!("Static tray command metadata");
        match self {
            Self::Open => tr!("Open"),
            Self::PauseAll => tr!("Pause all"),
            Self::ResumeAll => tr!("Resume all"),
            Self::Quit => tr!("Quit"),
        }
    }

    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        orbist_trace::skip!("Map native menu identifiers to tray commands");
        Self::ALL
            .into_iter()
            .chain([Self::ResumeAll])
            .find(|action| action.id() == id)
    }
}
