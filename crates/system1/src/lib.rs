use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    OpenRouterJev,
    CloudflareClef,
    CloudflareClairic,
    GoogleGeminiDecision1,
    CheapestSlotted,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Limits {
    pub prompt_bytes: u32,
    pub output_bytes: u32,
    pub schema_bytes: u32,
    pub deadline_ms: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Config {
    pub chain: Vec<Target>,
    pub limits: Limits,
    pub tiers: bool,
    pub skills: bool,
    pub compress: bool,
    pub extract: bool,
    pub prune: bool,
    pub terse: bool,
    pub standalone: bool,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain: Option<Vec<Target>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<Limits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tiers: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skills: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compress: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extract: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prune: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terse: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub standalone: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Scope {
    Computer { machine: String },
    Project { machine: String, project: String },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Snapshot {
    pub scope: Scope,
    pub revision: u64,
    pub applied_revision: u64,
    pub computer_revision: u64,
    pub overrides: Overrides,
    pub effective: Config,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Question {
    Choose { subject: String, ids: Vec<String> },
    Skills { subject: String, ids: Vec<String> },
    Extract { blocks: Vec<(u32, String)> },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Answer {
    Choice(String),
    Skills(Vec<String>),
    Spans(Vec<std::ops::Range<u32>>),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Failure {
    Unavailable,
    MissingKey,
    Timeout,
    Invalid,
    Denied,
    Revoked,
    Exhausted,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Attempt {
    pub target: Target,
    pub result: Result<Answer, Failure>,
    pub usage: Spend,
}
pub trait Provider {
    fn ask(&mut self, target: Target, question: &Question, remaining_ms: u32) -> Attempt;
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Slot {
    pub id: String,
    pub estimated_micros: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Tier {
    Low,
    Medium,
    High,
    Premium,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Candidate {
    pub id: String,
    pub tier: Tier,
    pub family: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Skill {
    pub id: String,
    pub category: String,
    pub description: String,
    pub keywords: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Bank {
    pub version: u16,
    pub skills: Vec<Skill>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit: Option<i32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Handle(pub String);
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Page {
    pub bytes: Vec<u8>,
    pub next: Option<u64>,
}
pub trait SpillStore {
    fn put(&mut self, original: &Output) -> Result<Handle, SpillError>;
    fn read(&self, handle: &Handle, offset: u64, limit: u32) -> Result<Page, SpillError>;
    fn remove(&mut self, handle: &Handle) -> Result<(), SpillError>;
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct PrunePolicy {
    pub max_bytes: u32,
    pub required: Vec<String>,
    pub called: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Tool {
    pub name: String,
    pub schema_bytes: u32,
    pub relevance: u32,
}
#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy, PartialOrd, Ord, Hash, Default,
)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Spend {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub usd_micros: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Savings {
    pub before: u64,
    pub after: u64,
    pub saved: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ConfigError {
    Limits,
    Chain,
    Version,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SpillError {
    Range,
    Unavailable,
    Storage,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct HookEvent {
    pub harness: String,
    pub event: String,
    pub session: String,
    pub operation: String,
    pub cwd: String,
    pub payload: serde_json::Value,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum HookResult {
    Unchanged,
    Append(String),
    Replace(serde_json::Value),
}
