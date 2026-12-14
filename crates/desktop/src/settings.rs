#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    Switch(bool),
    Value(String),
    Segmented {
        options: Vec<String>,
        picked: usize,
    },
    Link {
        action: String,
        value: Option<String>,
    },
    Button {
        action: String,
        danger: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsRow {
    pub icon: &'static str,
    pub label: String,
    pub hint: Option<String>,
    pub keycap: Option<String>,
    pub control: Control,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsSection {
    pub name: String,
    pub rows: Vec<SettingsRow>,
}
