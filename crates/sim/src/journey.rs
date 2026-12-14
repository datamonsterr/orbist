use crate::Sim;

#[derive(Debug, thiserror::Error)]
#[error("unsupported simulation operation: {0}")]
pub struct Unsupported(pub &'static str);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action<'a> {
    Account(&'a str, &'a str),
    AdvanceMove(&'a str),
    Answer(&'a str, &'a str),
    Approve(&'a str, &'a str),
    Ask(&'a str, &'a str, &'a str),
    Attach(&'a str),
    Back,
    Batch(&'a str),
    Block(&'a str, &'a str),
    Brief(&'a str),
    Browse(&'a str, &'a str),
    Check(&'a str, &'a str),
    Claim(&'a str),
    Close(&'a str),
    ConfirmReset(&'a str),
    Copy(&'a str, &'a str),
    CrashAt(&'a str),
    CreateProject(&'a str, &'a str),
    Deliver(&'a str),
    Discover(&'a str),
    Dispatch(&'a str, &'a str),
    Draft(&'a str, &'a str),
    Edit(&'a str, &'a str),
    Emit(&'a str, &'a str, &'a str),
    Enroll(&'a str, &'a str),
    ExpireSession(&'a str),
    Fault(&'a str),
    Fence(&'a str),
    Follow(&'a str, &'a str, &'a str),
    Grant(&'a str, &'a str),
    HeadlessJoin(&'a str, &'a str),
    Hold(&'a str, &'a str),
    IdentityFault(&'a str),
    Instruct(&'a str, &'a str),
    IntakeRule(&'a str, &'a str),
    Invoke(&'a str, &'a str),
    Launch(&'a str),
    ManualRecovery(&'a str),
    MoveHome(&'a str),
    MoveTask(&'a str, &'a str),
    OpenFile(&'a str),
    OpenHistory(&'a str),
    Pause(&'a str),
    Pin(&'a str, &'a str, &'a str, &'a str),
    Place(&'a str, &'a str),
    Prepare(&'a str),
    Promote,
    Publish(&'a str, &'a str),
    QueueInput(&'a str, &'a str),
    Quota(&'a str, &'a str, &'a str),
    RaceAnswers(&'a str, &'a str, &'a str),
    RaceCalls(&'a str, &'a str, &'a str),
    Reconcile(&'a str),
    Release(&'a str, &'a str),
    ReleaseUnstarted(&'a str, &'a str),
    ReplaceSession(&'a str),
    Replay(&'a str),
    Reply(&'a str, &'a str),
    Resolve(&'a str, &'a str),
    Restrict(&'a str, &'a str),
    RetryOn(&'a str, &'a str),
    Return(&'a str),
    Review(&'a str, &'a str),
    Revoke(&'a str),
    Seen(&'a str, &'a str),
    Select(&'a str),
    SignIn(&'a str, &'a str),
    Slots(&'a str, &'a str),
    Spend(&'a str, &'a str, &'a str),
    Start(&'a str, &'a str),
    Steer(&'a str, &'a str),
    SwitchModel(&'a str, &'a str),
    Take(&'a str),
    Turn(&'a str, &'a str),
    Update(&'a str, &'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Record<'a> {
    Accounts,
    Attempts,
    Blocked(&'a str),
    Brief,
    Charges(&'a str),
    Completed,
    Consumed,
    Conversation(&'a str),
    Cookies(&'a str),
    Decisions,
    Disclosures,
    Draft(&'a str),
    Effects,
    Evidence(&'a str),
    Fenced,
    File(&'a str),
    Focus,
    Frames(&'a str),
    Grants(&'a str),
    Held,
    Inbox(&'a str),
    Inputs(&'a str),
    Instructions(&'a str),
    LastContact,
    Launches,
    MoveStage,
    Nearby,
    Notice,
    Owner(&'a str),
    Paired(&'a str),
    PeakWriters,
    Prompts,
    Queue,
    Receipts(&'a str),
    ReceiverProgress,
    Recovery(&'a str),
    Refusals,
    Remaining(&'a str),
    Resumes(&'a str),
    Running,
    Steps,
    Tasks(&'a str),
    Unread,
    Verified(&'a str),
    Version,
    Writers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    System,
    BuiltIn,
}

impl Sim {
    pub fn live(_backend: Backend) -> Result<Self, Unsupported> {
        Err(Unsupported("live tailnet fleet"))
    }
}
impl Sim {
    pub fn act(&mut self, _device: &str, _action: Action<'_>) -> Result<(), Unsupported> {
        Err(Unsupported("action"))
    }
    pub fn history(&self, _device: &str, _record: Record<'_>) -> Result<Vec<String>, Unsupported> {
        Err(Unsupported("history"))
    }
}
