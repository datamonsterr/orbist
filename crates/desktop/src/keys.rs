use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    Search,
    Cards,
    Board,
    FindTask,
    Settings,
    SwitchFirstMate,
    PreviousCrew,
    NextCrew,
    PreviousCard,
    NextCard,
    PutAside,
    PutAllAside,
    Maximize,
    FindInCard,
    PointAt,
    MainMessage,
    Open,
    Dismiss,
}

impl Command {
    pub const ALL: [Self; 18] = [
        Self::Search,
        Self::Cards,
        Self::Board,
        Self::FindTask,
        Self::Settings,
        Self::SwitchFirstMate,
        Self::PreviousCrew,
        Self::NextCrew,
        Self::PreviousCard,
        Self::NextCard,
        Self::PutAside,
        Self::PutAllAside,
        Self::Maximize,
        Self::FindInCard,
        Self::PointAt,
        Self::MainMessage,
        Self::Open,
        Self::Dismiss,
    ];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Search => tr!("Search"),
            Self::Cards => tr!("Open cards"),
            Self::Board => tr!("Task board"),
            Self::FindTask => tr!("Find a task"),
            Self::Settings => tr!("Settings"),
            Self::SwitchFirstMate => tr!("Switch first mate"),
            Self::PreviousCrew => tr!("Previous crewmate"),
            Self::NextCrew => tr!("Next crewmate"),
            Self::PreviousCard => tr!("Previous card"),
            Self::NextCard => tr!("Next card"),
            Self::PutAside => tr!("Put card aside"),
            Self::PutAllAside => tr!("Put every card aside"),
            Self::Maximize => tr!("Maximize the card"),
            Self::FindInCard => tr!("Find in this card"),
            Self::PointAt => tr!("Point at a part"),
            Self::MainMessage => tr!("Main message"),
            Self::Open => tr!("Open"),
            Self::Dismiss => tr!("Close"),
        }
    }

    #[must_use]
    pub fn default_keystroke(self) -> &'static str {
        let mac = cfg!(target_os = "macos");
        let pick = |cmd, ctrl| if mac { cmd } else { ctrl };
        match self {
            Self::Search => pick("cmd-k", "ctrl-k"),
            Self::Cards => pick("cmd-j", "ctrl-j"),
            Self::Board => pick("cmd-b", "ctrl-b"),
            Self::FindTask => pick("cmd-shift-f", "ctrl-shift-f"),
            Self::Settings => pick("cmd-,", "ctrl-,"),
            Self::SwitchFirstMate => "ctrl-tab",
            Self::PreviousCrew => "alt-left",
            Self::NextCrew => "alt-right",
            Self::PreviousCard => pick("cmd-shift-[", "ctrl-shift-["),
            Self::NextCard => pick("cmd-shift-]", "ctrl-shift-]"),
            Self::PutAside => pick("cmd-shift-x", "ctrl-shift-x"),
            Self::PutAllAside => pick("cmd-alt-x", "ctrl-alt-x"),
            Self::Maximize => pick("cmd-shift-e", "ctrl-shift-e"),
            Self::FindInCard => pick("cmd-f", "ctrl-f"),
            Self::PointAt => pick("cmd-shift-a", "ctrl-shift-a"),
            Self::MainMessage => pick("cmd-l", "ctrl-l"),
            Self::Open => "enter",
            Self::Dismiss => "escape",
        }
    }

    #[must_use]
    pub fn keycap(self) -> String {
        keycap_for(self.default_keystroke())
    }

    #[must_use]
    pub fn accessible_label(self) -> String {
        labelled(self.name(), &self.keycap())
    }
}

#[must_use]
pub fn keycap_for(keystroke: &str) -> String {
    let mac = cfg!(target_os = "macos");
    let parts: Vec<String> = keystroke
        .split('-')
        .map(|part| match part {
            "cmd" => "⌘".to_owned(),
            "ctrl" if mac && !keystroke.ends_with("tab") => "⌃".to_owned(),
            "ctrl" => tr!("Ctrl").to_owned(),
            "shift" if mac => "⇧".to_owned(),
            "shift" => tr!("Shift").to_owned(),
            "alt" if mac => "⌥".to_owned(),
            "alt" => tr!("Alt").to_owned(),
            "enter" => "⏎".to_owned(),
            "escape" => tr!("Esc").to_owned(),
            "tab" => tr!("Tab").to_owned(),
            "left" => "←".to_owned(),
            "right" => "→".to_owned(),
            other => other.to_uppercase(),
        })
        .collect();
    parts.join(if mac { "" } else { "+" })
}

#[must_use]
pub fn primary_keystroke(key: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    format!("{modifier}-{key}")
}

#[must_use]
pub fn labelled(name: &str, keycap: &str) -> String {
    format!("{name}, {keycap}")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    changes: HashMap<Command, Option<String>>,
}

impl Keymap {
    pub const SCOPE: &'static str = "Everywhere in Orbist, also while typing";

    #[must_use]
    pub fn keystroke(&self, command: Command) -> Option<String> {
        self.changes.get(&command).map_or_else(
            || Some(command.default_keystroke().to_owned()),
            Clone::clone,
        )
    }

    #[must_use]
    pub fn keycap(&self, command: Command) -> String {
        self.keystroke(command)
            .map_or_else(|| tr!("unbound").to_owned(), |stroke| keycap_for(&stroke))
    }

    pub fn record(&mut self, command: Command, keystroke: &str) -> Result<(), Command> {
        if let Some(other) = Command::ALL
            .into_iter()
            .find(|other| *other != command && self.keystroke(*other).as_deref() == Some(keystroke))
        {
            return Err(other);
        }
        self.changes.insert(command, Some(keystroke.to_owned()));
        Ok(())
    }

    pub fn remove(&mut self, command: Command) {
        self.changes.insert(command, None);
    }

    pub fn reset(&mut self, command: Command) {
        self.changes.remove(&command);
    }

    #[must_use]
    pub fn changed(&self, command: Command) -> bool {
        self.changes.contains_key(&command)
    }
}
