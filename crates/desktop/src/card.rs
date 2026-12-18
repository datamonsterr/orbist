#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    Decision,
    QuickAnswer,
    Note,
    Ended,
    Past,
    RequiredAction,
    Secrets,
    Setup,
    Attention,
    Merge,
    Guide,
}

impl Chip {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Decision | Self::Guide => "Decision",
            Self::QuickAnswer => "Quick answer",
            Self::Note => "Note",
            Self::Ended => "Ended",
            Self::Past => "Past",
            Self::RequiredAction => "Required action",
            Self::Secrets => "Secrets",
            Self::Setup => "Setup",
            Self::Attention => "Attention",
            Self::Merge => "Merge",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Plain,
    Accent,
    Ember,
    Lava,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    pub label: String,
    pub value: String,
    pub tone: Tone,
}

#[must_use]
pub fn fact(label: &str, value: &str) -> Fact {
    Fact {
        label: label.to_owned(),
        value: value.to_owned(),
        tone: Tone::Plain,
    }
}

impl Fact {
    #[must_use]
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    #[must_use]
    pub fn spoken(&self) -> String {
        if self.value.is_empty() {
            mask(&self.label)
        } else {
            format!("{}: {}", self.label, mask(&self.value))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Done,
    Current,
    Waiting,
    Failed,
}

impl StepState {
    #[must_use]
    pub const fn spoken(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Current => "now",
            Self::Waiting => "waiting",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub label: String,
    pub state: StepState,
    pub after: Option<String>,
}

#[must_use]
pub fn step(label: &str, state: StepState) -> Step {
    Step {
        label: label.to_owned(),
        state,
        after: None,
    }
}

impl Step {
    #[must_use]
    pub fn after(mut self, after: &str) -> Self {
        self.after = Some(after.to_owned());
        self
    }

    #[must_use]
    pub fn spoken(&self) -> String {
        let mut text = format!("{}, {}", self.label, self.state.spoken());
        if let Some(after) = &self.after {
            text.push_str(", starts after ");
            text.push_str(after);
        }
        text
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Figure {
    None,
    Rows {
        caption: String,
        rows: Vec<Fact>,
    },
    Steps {
        caption: String,
        steps: Vec<Step>,
    },
    BeforeAfter {
        before: String,
        after: String,
    },
    Tradeoff {
        x: String,
        y: String,
        options: Vec<Spot>,
    },
    Prototype {
        caption: String,
        controls: Vec<String>,
    },
    Motion {
        caption: String,
        millis: u32,
    },
    Swimlane {
        caption: String,
        lanes: Vec<Fact>,
    },
    Command {
        shell: String,
        done_when: String,
    },
    SignIn {
        wait: String,
    },
    Log {
        lines: Vec<String>,
    },
    Timeline {
        stuck: String,
    },
}

impl Figure {
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::None => "no figure",
            Self::Rows { .. } => "rows",
            Self::Steps { .. } => "steps",
            Self::BeforeAfter { .. } => "before and after",
            Self::Tradeoff { .. } => "tradeoff map",
            Self::Prototype { .. } => "prototype",
            Self::Motion { .. } => "motion preview",
            Self::Swimlane { .. } => "swimlane",
            Self::Command { .. } => "command",
            Self::SignIn { .. } => "sign-in",
            Self::Log { .. } => "log",
            Self::Timeline { .. } => "timeline",
        }
    }

    #[must_use]
    pub fn spoken(&self) -> Vec<String> {
        let headed = |caption: &str, lines: Vec<String>| {
            std::iter::once(caption.to_owned()).chain(lines).collect()
        };
        match self {
            Self::None => Vec::new(),
            Self::Rows { caption, rows } => {
                headed(caption, rows.iter().map(Fact::spoken).collect())
            }
            Self::Steps { caption, steps } => {
                headed(caption, steps.iter().map(Step::spoken).collect())
            }
            Self::Swimlane { caption, lanes } => {
                headed(caption, lanes.iter().map(Fact::spoken).collect())
            }
            Self::BeforeAfter { before, after } => {
                vec![format!("Before: {before}"), format!("After: {after}")]
            }
            Self::Tradeoff { x, y, options } => headed(
                &format!("Tradeoff of {x} against {y}"),
                options.iter().map(|spot| spot.label.clone()).collect(),
            ),
            Self::Prototype { caption, controls } => headed(caption, controls.clone()),
            Self::Motion { caption, millis } => vec![format!("{caption}, {millis} ms")],
            Self::Command { shell, done_when } => {
                vec![mask(shell), done_when.clone()]
            }
            Self::SignIn { wait } => vec![wait.clone()],
            Self::Log { lines } => lines.iter().map(|line| mask(line)).collect(),
            Self::Timeline { stuck } => vec![format!("No activity for {stuck}")],
        }
    }

    #[must_use]
    pub const fn holds_the_lead(&self) -> bool {
        matches!(
            self,
            Self::SignIn { .. } | Self::Log { .. } | Self::Timeline { .. }
        )
    }

    #[must_use]
    pub fn highlighted(&self) -> usize {
        let tones = |facts: &[Fact]| facts.iter().filter(|fact| fact.tone != Tone::Plain).count();
        match self {
            Self::Rows { rows, .. } => tones(rows),
            Self::Swimlane { lanes, .. } => tones(lanes),
            Self::Steps { steps, .. } => steps
                .iter()
                .filter(|step| matches!(step.state, StepState::Current | StepState::Failed))
                .count(),
            Self::Tradeoff { .. }
            | Self::BeforeAfter { .. }
            | Self::Prototype { .. }
            | Self::Motion { .. }
            | Self::Command { .. }
            | Self::SignIn { .. }
            | Self::Log { .. }
            | Self::Timeline { .. } => 1,
            Self::None => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hotkey {
    None,
    Enter,
    Escape,
    Primary(&'static str),
    PrimaryEnter,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub label: String,
    pub hotkey: Hotkey,
    pub primary: bool,
    pub enabled: bool,
}

#[must_use]
pub fn glyph(label: &str) -> Option<&'static str> {
    match label {
        "Run in Terminal" => Some("terminal"),
        "Open settings" => Some("general"),
        "Sign in" => Some("user"),
        "Retry" => Some("reset"),
        "Nudge" => Some("bolt"),
        "Discard" => Some("trash"),
        "Back to backlog" => Some("back"),
        _ => None,
    }
}

#[must_use]
pub fn primary(label: &str) -> Action {
    Action {
        label: label.to_owned(),
        hotkey: Hotkey::Enter,
        primary: true,
        enabled: true,
    }
}

#[must_use]
pub fn secondary(label: &str, hotkey: Hotkey) -> Action {
    Action {
        label: label.to_owned(),
        hotkey,
        primary: false,
        enabled: true,
    }
}

impl Action {
    #[must_use]
    pub fn key(mut self, hotkey: Hotkey) -> Self {
        self.hotkey = hotkey;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detail {
    pub label: String,
    pub lines: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub id: String,
    pub title: String,
    pub byline: String,
    pub chip: Chip,
    pub lead: String,
    pub facts: Vec<Fact>,
    pub figure: Figure,
    pub choices: Vec<String>,
    pub actions: Vec<Action>,
    pub details: Vec<Detail>,
    pub evidence: Vec<String>,
    pub claims: Vec<String>,
    pub verdict: String,
    pub patches: Vec<Detail>,
    pub task: Option<String>,
    pub risk: Option<String>,
    pub command: Option<String>,
}

impl Card {
    #[must_use]
    pub fn new(id: &str, chip: Chip, title: &str, byline: &str) -> Self {
        orbist_trace::skip!("Pure in-memory card constructor");
        Self {
            id: id.to_owned(),
            title: title.to_owned(),
            byline: byline.to_owned(),
            chip,
            lead: String::new(),
            facts: Vec::new(),
            figure: Figure::None,
            choices: Vec::new(),
            actions: Vec::new(),
            details: Vec::new(),
            evidence: Vec::new(),
            claims: Vec::new(),
            verdict: String::new(),
            patches: Vec::new(),
            task: None,
            risk: None,
            command: None,
        }
    }

    #[must_use]
    pub fn task(mut self, task: &str) -> Self {
        orbist_trace::skip!("Pure builder setting the card's task key");
        self.task = Some(task.to_owned());
        self
    }

    #[must_use]
    pub fn risk(mut self, risk: Option<&str>) -> Self {
        orbist_trace::skip!("Pure builder setting the card's risk class");
        self.risk = risk.map(str::to_owned);
        self
    }

    #[must_use]
    pub fn command(mut self, command: Option<&str>) -> Self {
        orbist_trace::skip!("Pure builder setting the card's raw command");
        self.command = command.map(str::to_owned);
        self
    }

    #[must_use]
    pub fn lead(mut self, lead: &str) -> Self {
        lead.clone_into(&mut self.lead);
        self
    }

    #[must_use]
    pub fn facts(mut self, facts: Vec<Fact>) -> Self {
        self.facts = facts;
        self
    }

    #[must_use]
    pub fn figure(mut self, figure: Figure) -> Self {
        self.figure = figure;
        self
    }

    #[must_use]
    pub fn rows(self, caption: &str, rows: Vec<Fact>) -> Self {
        let caption = caption.to_owned();
        self.figure(Figure::Rows { caption, rows })
    }

    #[must_use]
    pub fn steps(self, caption: &str, steps: Vec<Step>) -> Self {
        let caption = caption.to_owned();
        self.figure(Figure::Steps { caption, steps })
    }

    #[must_use]
    pub fn claims(mut self, claims: &[&str]) -> Self {
        self.claims = claims.iter().map(|claim| (*claim).to_owned()).collect();
        self
    }

    #[must_use]
    pub fn verdict(mut self, verdict: &str) -> Self {
        verdict.clone_into(&mut self.verdict);
        self
    }

    #[must_use]
    pub fn patch(mut self, file: &str, lines: &[&str]) -> Self {
        self.patches.push(Detail {
            label: file.to_owned(),
            lines: lines.iter().map(|line| (*line).to_owned()).collect(),
            notes: Vec::new(),
        });
        self
    }

    #[must_use]
    pub fn choices(mut self, choices: &[&str]) -> Self {
        self.choices = choices.iter().map(|choice| (*choice).to_owned()).collect();
        self
    }

    #[must_use]
    pub fn action(mut self, action: Action) -> Self {
        self.actions.push(action);
        self
    }

    #[must_use]
    pub fn detail(mut self, label: &str, lines: &[&str]) -> Self {
        self.details.push(Detail {
            label: label.to_owned(),
            lines: lines.iter().map(|line| (*line).to_owned()).collect(),
            notes: Vec::new(),
        });
        self
    }

    #[must_use]
    pub fn notes(mut self, notes: &[&str]) -> Self {
        if let Some(detail) = self.details.last_mut() {
            detail.notes = notes.iter().map(|note| (*note).to_owned()).collect();
        }
        self
    }

    #[must_use]
    pub fn evidence(mut self, files: &[&str]) -> Self {
        self.evidence = files.iter().map(|file| (*file).to_owned()).collect();
        self
    }

    pub(crate) fn action_label<'a>(&self, action: &'a Action) -> &'a str {
        orbist_trace::skip!("Localizes card labels without changing the submitted answer");
        match action.label.as_str() {
            "Rewind conversation only" if self.id.starts_with("rewind/") => {
                tr!("Rewind conversation only")
            }
            "Reconcile" if self.id.starts_with("effect/") => tr!("Reconcile"),
            label => label,
        }
    }

    #[must_use]
    pub fn primary_action(&self) -> Option<&Action> {
        self.actions.iter().find(|action| action.primary)
    }

    #[must_use]
    pub fn spoken(&self) -> Vec<String> {
        orbist_trace::skip!("Builds spoken card text without submitting a decision");
        let mut lines = vec![
            format!("{}, {}", self.chip.label(), self.title),
            self.byline.clone(),
            mask(&self.lead),
        ];
        lines.extend(self.facts.iter().map(Fact::spoken));
        lines.extend(self.figure.spoken());
        lines.extend(self.choices.iter().cloned());
        lines.extend(
            self.actions
                .iter()
                .map(|action| self.action_label(action).to_owned()),
        );
        lines.retain(|line| !line.is_empty());
        lines
    }
}

const SECRET_PREFIXES: [&str; 5] = ["sk-", "ghp_", "gho_", "xoxb-", "Bearer:"];
const SECRET_NAMES: [&str; 4] = ["KEY=", "TOKEN=", "SECRET=", "PASSWORD="];
pub const MASK: &str = "••••";

#[must_use]
pub fn mask(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            if SECRET_PREFIXES
                .iter()
                .any(|prefix| word.starts_with(prefix))
            {
                return MASK.to_owned();
            }
            match SECRET_NAMES
                .iter()
                .find_map(|name| word.find(name).map(|at| at + name.len()))
            {
                Some(at) if at < word.len() => format!("{}{MASK}", &word[..at]),
                _ => word.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
