use std::collections::HashSet;
use std::rc::Rc;

use crate::card::Card;
use crate::cases::crew_card;
use crate::settings::SettingsSection;
use crate::sources::SettingsSources;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Claude,
    Codex,
    Antigravity,
    Cursor,
    Grok,
    Pi,
}

impl Provider {
    pub const ALL: [Self; 6] = [
        Self::Claude,
        Self::Codex,
        Self::Antigravity,
        Self::Cursor,
        Self::Grok,
        Self::Pi,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Cursor => "Cursor",
            Self::Grok => "Grok",
            Self::Pi => "Pi",
        }
    }

    #[must_use]
    pub const fn mark_path(self) -> &'static str {
        match self {
            Self::Claude => "marks/claude.svg",
            Self::Codex => "marks/codex.svg",
            Self::Antigravity => "marks/antigravity.svg",
            Self::Cursor => "marks/cursor.svg",
            Self::Grok => "marks/grok.svg",
            Self::Pi => "marks/pi.svg",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RingStyle {
    Dashed,
    Blocked,
    Comet,
    Beacon,
    Broken,
    Ticked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrewState {
    Queued,
    Blocked,
    Working,
    Asking,
    Failed,
    Landed,
}

impl CrewState {
    pub const ALL: [Self; 6] = [
        Self::Queued,
        Self::Blocked,
        Self::Working,
        Self::Asking,
        Self::Failed,
        Self::Landed,
    ];

    #[must_use]
    pub const fn spoken(self) -> &'static str {
        orbist_trace::skip!("Pure label lookup for crew state");
        match self {
            Self::Queued => "queued",
            Self::Blocked => "blocked",
            Self::Working => "working",
            Self::Asking => "asking you",
            Self::Failed => "failed",
            Self::Landed => "landed",
        }
    }

    #[must_use]
    pub const fn ring(self) -> RingStyle {
        orbist_trace::skip!("Pure ring style lookup for crew state");
        match self {
            Self::Queued => RingStyle::Dashed,
            Self::Blocked => RingStyle::Blocked,
            Self::Working => RingStyle::Comet,
            Self::Asking => RingStyle::Beacon,
            Self::Failed => RingStyle::Broken,
            Self::Landed => RingStyle::Ticked,
        }
    }

    #[must_use]
    pub const fn primary_action(self) -> &'static str {
        orbist_trace::skip!("Pure primary action lookup for crew state");
        match self {
            Self::Queued | Self::Blocked | Self::Working => "Open card",
            Self::Asking => "Answer",
            Self::Failed => "Retry",
            Self::Landed => "Review",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PodSize {
    Small,
    Medium,
    Large,
    ExtraLarge,
}

impl PodSize {
    #[must_use]
    pub const fn from_complexity(complexity: u8) -> Self {
        match complexity {
            0 | 1 => Self::Small,
            2 => Self::Medium,
            3 => Self::Large,
            _ => Self::ExtraLarge,
        }
    }

    #[must_use]
    pub const fn diameter(self) -> f32 {
        match self {
            Self::Small => 24.0,
            Self::Medium => 32.0,
            Self::Large => 44.0,
            Self::ExtraLarge => 58.0,
        }
    }

    #[must_use]
    pub const fn letter(self) -> &'static str {
        match self {
            Self::Small => "S",
            Self::Medium => "M",
            Self::Large => "L",
            Self::ExtraLarge => "XL",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanStep {
    pub id: String,
    pub title: String,
    pub state: crate::card::StepState,
    pub parents: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crewmate {
    pub key: String,
    pub title: String,
    pub provider: Provider,
    pub state: CrewState,
    pub size: PodSize,
    pub note: String,
    pub machine: String,
    pub elapsed: String,
    pub files: String,
    pub steps_done: u8,
    pub steps_total: u8,
    pub steps: Vec<PlanStep>,
    pub dependencies: Vec<String>,
    pub copy_path: Option<String>,
}

impl Crewmate {
    #[must_use]
    pub fn accessible_label(&self) -> String {
        format!(
            "{} {}, {}, {}, size {}",
            self.key,
            self.title,
            self.provider.name(),
            self.state.spoken(),
            self.size.letter()
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speaker {
    Captain,
    FirstMate,
}

#[must_use]
pub fn pinned(account: &str) -> String {
    format!("Pinned:{account}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub key: String,
    pub text: String,
    pub age: String,
    pub state: CrewState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub speaker: Speaker,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirstMate {
    pub appearance: Option<[u8; 2]>,
    pub id: String,
    pub name: String,
    pub folder: Option<String>,
    pub branch: Option<String>,
    pub purpose: String,
    pub crew: Vec<Crewmate>,
    pub history: Vec<Turn>,
    pub recalled: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quota {
    pub provider: Provider,
    pub used_percent: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resume {
    pub active: String,
    pub recent: Vec<String>,
    pub drafts: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub id: String,
    pub text: String,
}

pub(crate) fn fresh_notices(latest: Vec<Notice>, announced: &mut HashSet<String>) -> Vec<Notice> {
    orbist_trace::skip!("Deduplicate private notifications before the shell announces them");
    let mut fresh: Vec<_> = latest
        .into_iter()
        .filter(|notice| announced.insert(notice.id.clone()))
        .collect();
    let completed: HashSet<_> = fresh
        .iter()
        .filter_map(|notice| notice.id.strip_prefix("done/").map(str::to_owned))
        .collect();
    fresh.retain(|notice| {
        !notice
            .id
            .strip_prefix("Review ")
            .and_then(|id| id.split_once(" · "))
            .is_some_and(|(task, _)| completed.contains(task))
    });
    fresh
}

#[test]
fn review_reminders_only_announce_after_a_separate_completion_refresh() {
    let notice = |id: &str| Notice {
        id: id.into(),
        text: String::new(),
    };
    let mut seen = HashSet::new();
    let batch = || {
        vec![
            notice("Review t1 · 2"),
            notice("done/t1"),
            notice("done/t2"),
        ]
    };
    assert_eq!(
        fresh_notices(batch(), &mut seen),
        [notice("done/t1"), notice("done/t2")]
    );
    assert_eq!(fresh_notices(batch(), &mut seen), [] as [Notice; 0]);
    let later = fresh_notices(vec![notice("done/t2"), notice("Review t2 · 3")], &mut seen);
    assert_eq!(later, [notice("Review t2 · 3")]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreRecoveryKind {
    Newer,
    Migration,
    Damaged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreRecovery {
    pub kind: StoreRecoveryKind,
    pub detail: String,
    pub preserved: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceNotice {
    pub text: String,
    pub retry: bool,
    pub reconnect: bool,
    pub pauses: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub text: String,
    pub draft: Option<(String, String)>,
    pub kept: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsent {
    pub key: String,
    pub words: String,
}

pub trait Workspace {
    fn navigation(&self) -> Option<&orbist_engine::desktop::Navigation> {
        orbist_trace::skip!("Fixture has no live desktop commands");
        None
    }
    fn keymap(&self) -> crate::keys::Keymap {
        orbist_trace::skip!("Fixture workspaces start with default shortcuts");
        crate::keys::Keymap::default()
    }

    fn save_keymap(&self, _keymap: &crate::keys::Keymap) {
        orbist_trace::skip!("Fixture workspaces keep shortcuts in the window");
    }

    fn first_mates(&self) -> &[FirstMate];
    fn quotas(&self) -> &[Quota];
    fn computer(&self) -> &str;
    fn needs_first_run(&self) -> bool;
    fn general_settings(&self) -> &[SettingsSection];
    fn sources(&self) -> &dyn SettingsSources;

    fn resume(&self) -> Option<Resume> {
        None
    }

    fn ask(&self, mate: &str, text: &str) -> bool {
        orbist_trace::skip!("The live capture submission records the request");
        self.capture(mate, orbist_protocol::Capture::Typed(text.to_owned()))
    }

    fn voice_model(&self) -> Option<std::path::PathBuf> {
        orbist_trace::skip!("Fixtures have no local model folder");
        None
    }

    fn capture(&self, _mate: &str, _capture: orbist_protocol::Capture) -> bool {
        orbist_trace::skip!("Fixtures do not send captured input");
        false
    }

    fn save_draft(&self, _mate: &str, _text: &str) {}

    fn viewing(&self, _mate: &str, _recent: &[String]) {}

    fn steer_target(&self, _task: &str) -> Option<&str> {
        orbist_trace::skip!("Fixture workspaces have no live inbox");
        None
    }

    fn steer_status(&self, _task: &str) -> Option<&'static str> {
        orbist_trace::skip!("Fixture workspaces have no delivery receipts");
        None
    }

    fn steer(&self, _task: &str, _target: &str, _message: &str) -> Result<(), String> {
        orbist_trace::skip!("Fixture workspaces cannot enqueue steering");
        Err(tr!("Steering unavailable").into())
    }

    fn task_tags(&self, _key: &str) -> Vec<String> {
        Vec::new()
    }

    fn knowledge_used(&self, _key: &str) -> usize {
        0
    }

    fn knowledge(&self) -> &[orbist_protocol::KnowledgeNodeView] {
        orbist_trace::skip!("Fixture workspaces have no persistent knowledge store");
        &[]
    }

    fn knowledge_collections(&self) -> &[orbist_protocol::KnowledgeCollectionView] {
        orbist_trace::skip!("Fixture workspaces have no knowledge collections");
        &[]
    }

    fn artifacts(&self) -> &[orbist_protocol::ArtifactView] {
        orbist_trace::skip!("Fixture workspaces have no persistent artifacts");
        &[]
    }

    fn task_trace(&self, _key: &str) -> Option<&orbist_protocol::TaskTraceView> {
        orbist_trace::skip!("Fixture workspaces have no live task trace");
        None
    }

    fn save_knowledge(
        &self,
        _id: &str,
        _collection: &str,
        _kind: orbist_protocol::KnowledgeKind,
        _text: &str,
        _source: &str,
    ) -> Result<(), String> {
        orbist_trace::skip!("Fixture workspaces cannot save knowledge");
        Ok(())
    }

    fn remove_knowledge(&self, _id: &str) -> Result<(), String> {
        orbist_trace::skip!("Fixture workspaces cannot remove knowledge");
        Ok(())
    }

    fn enable_knowledge_collection(&self, _collection: &str, _enabled: bool) -> Result<(), String> {
        orbist_trace::skip!("Fixture workspaces cannot change knowledge collections");
        Ok(())
    }

    fn recent_completion(&self, _key: &str) -> bool {
        orbist_trace::skip!("Fixture tasks represent this week");
        true
    }

    fn backlogged(&self, _key: &str) -> bool {
        false
    }

    fn save_artifact(&self, _mate: &str, _name: &str) -> Result<std::path::PathBuf, String> {
        Err(tr!("This file is not on this computer").to_owned())
    }

    fn picture_details(&self, _name: &str) -> Option<String> {
        None
    }

    fn finish_first_run(&self) {}

    fn desktop_key(&self) -> Option<String> {
        None
    }

    fn join_home(&self, _link: &str) -> Result<(), String> {
        Ok(())
    }

    fn leave_home(&self) {}

    fn home_failure(&self) -> Option<String> {
        None
    }

    fn home_reached(&self) -> bool {
        false
    }

    fn decide(&self, _card: &Card, _answer: &str, _replies: bool) -> Result<(), String> {
        Ok(())
    }

    fn notices(&self) -> Vec<Notice> {
        Vec::new()
    }

    fn follow(&self, _notice: &str) -> Option<(String, String)> {
        None
    }

    fn notice_mate(&self, _notice: &str) -> Option<String> {
        orbist_trace::skip!("Fixture workspaces have no live notice routing");
        None
    }

    fn pinned_notes(&self, _mate: &str) -> Vec<orbist_protocol::PinnedNoteView> {
        orbist_trace::skip!("Fixture workspaces have no persisted pinned notes");
        Vec::new()
    }

    fn pin_note(&self, _note: orbist_protocol::PinnedNoteView) -> Result<(), String> {
        orbist_trace::skip!("Fixture workspaces do not persist pinned notes");
        Ok(())
    }

    fn unpin_note(&self, _id: &str) -> Result<(), String> {
        orbist_trace::skip!("Fixture workspaces do not persist pinned notes");
        Ok(())
    }

    fn activity(&self, _mate: &str) -> Vec<Event> {
        Vec::new()
    }

    fn service(&self) -> Option<ServiceNotice> {
        None
    }

    fn connected(&self) -> bool {
        orbist_trace::skip!("Fixture workspaces are always treated as connected");
        true
    }

    fn store_recovery(&self) -> Option<StoreRecovery> {
        orbist_trace::skip!("Workspaces without a local store failure have no recovery screen");
        None
    }

    fn preview_retain(&self, _scope: &str, _older_than: u64) -> Result<usize, String> {
        orbist_trace::skip!("Default fixture retention preview has no local store");
        Ok(0)
    }

    fn confirm_retain(
        &self,
        _scope: &str,
        _older_than: u64,
        _confirm_scope: &str,
        _confirm_older_than: u64,
    ) -> Result<usize, String> {
        orbist_trace::skip!("Default fixture retention confirm has no local store");
        Ok(0)
    }

    fn reset_data(&self, _scopes: &[String], _confirm_scopes: &[String]) -> Result<(), String> {
        orbist_trace::skip!("Default fixture reset has no local store");
        Ok(())
    }

    fn retry_service(&self) {}

    fn unsent(&self) -> Option<Unsent> {
        None
    }

    fn resend(&self, _key: &str) {}

    fn discard(&self, _key: &str) {}

    fn failure(&self) -> Option<Failure> {
        None
    }

    fn pump(&self) -> bool {
        false
    }

    fn login_mode(&self, _mate: &str) -> String {
        "Auto".to_owned()
    }

    fn choose_login(&self, _mate: &str, _mode: &str) -> Result<(), String> {
        Ok(())
    }

    fn restore_checkpoint(&self, _task: &str, _at: u64) -> Result<(), String> {
        orbist_trace::skip!("Offline workspaces do not offer checkpoint restore");
        Err("Restore unavailable".into())
    }

    fn recovery(&self, _key: &str) -> Option<&orbist_protocol::RecoveryView> {
        None
    }

    fn tool_budget(&self, _key: &str) -> Option<(usize, usize, bool)> {
        None
    }

    fn refreshed(&self) -> Option<Rc<dyn Workspace>> {
        None
    }

    fn legacy_installs(&self) -> Vec<String> {
        Vec::new()
    }

    fn card_update(&self, _id: &str) -> Option<&str> {
        None
    }

    fn deck(&self, id: &str) -> Vec<Card> {
        self.cards(id).into_iter().map(crew_card).collect()
    }

    fn first_mate(&self, id: &str) -> Option<&FirstMate> {
        self.first_mates().iter().find(|mate| mate.id == id)
    }

    fn cards(&self, id: &str) -> Vec<&Crewmate> {
        let Some(mate) = self.first_mate(id) else {
            return Vec::new();
        };
        [CrewState::Asking, CrewState::Failed, CrewState::Landed]
            .into_iter()
            .flat_map(|state| mate.crew.iter().filter(move |crew| crew.state == state))
            .collect()
    }
}
