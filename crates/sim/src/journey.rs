use crate::Sim;

#[derive(Debug, thiserror::Error)]
#[error("unsupported simulation operation: {0}")]
pub struct Unsupported(pub &'static str);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action<'a> {
    Account(&'a str, &'a str),
    Answer(&'a str, &'a str),
    Ask(&'a str, &'a str, &'a str),
    Batch(&'a str),
    Block(&'a str, &'a str),
    CrashAt(&'a str),
    Deliver(&'a str),
    Edit(&'a str, &'a str),
    ExpireSession(&'a str),
    Hold(&'a str, &'a str),
    IdentityFault(&'a str),
    Launch(&'a str),
    OpenHistory(&'a str),
    Pin(&'a str, &'a str, &'a str, &'a str),
    Prepare(&'a str),
    Publish(&'a str, &'a str),
    Quota(&'a str, &'a str, &'a str),
    RaceAnswers(&'a str, &'a str, &'a str),
    Replay(&'a str),
    Reply(&'a str, &'a str),
    Restrict(&'a str, &'a str),
    Seen(&'a str, &'a str),
    Slots(&'a str, &'a str),
    Spend(&'a str, &'a str, &'a str),
    Start(&'a str, &'a str),
    Steer(&'a str, &'a str),
    SwitchModel(&'a str, &'a str),
    Turn(&'a str, &'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Record<'a> {
    Blocked(&'a str),
    Charges(&'a str),
    Completed,
    Conversation(&'a str),
    Decisions,
    Disclosures,
    Effects,
    File(&'a str),
    Inbox(&'a str),
    Launches,
    Queue,
    Receipts(&'a str),
    Recovery(&'a str),
    Refusals,
    Remaining(&'a str),
    Resumes(&'a str),
    Running,
    Tasks(&'a str),
    Unread,
}

impl Sim {
    pub fn act(&mut self, _device: &str, _action: Action<'_>) -> Result<(), Unsupported> {
        Err(Unsupported("action"))
    }
    pub fn history(&self, _device: &str, _record: Record<'_>) -> Result<Vec<String>, Unsupported> {
        Err(Unsupported("history"))
    }
}
