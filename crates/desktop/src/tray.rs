#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Open,
    PauseAll,
    Quit,
}

impl TrayAction {
    pub const ALL: [Self; 3] = [Self::Open, Self::PauseAll, Self::Quit];

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::PauseAll => "pause-all",
            Self::Quit => "quit",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => tr!("Open"),
            Self::PauseAll => tr!("Pause all"),
            Self::Quit => tr!("Quit"),
        }
    }

    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.id() == id)
    }
}
