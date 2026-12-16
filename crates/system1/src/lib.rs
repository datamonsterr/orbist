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
#[allow(clippy::struct_excessive_bools)]
pub struct Config {
    #[serde(default)]
    pub enabled: bool,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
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
#[derive(Default)]
pub struct AttemptContext<'a> {
    pub session: Option<&'a str>,
    pub model: Option<&'a str>,
    pub slot: Option<&'a str>,
}

pub trait Provider {
    fn attempt_context(&self) -> AttemptContext<'_> {
        orbist_trace::skip!(
            "Providers without model metadata use an empty context for system1.attempt"
        );
        AttemptContext::default()
    }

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

mod compression;
pub use compression::{compress, prune, relevance};
use std::collections::BTreeSet;

impl Default for Config {
    fn default() -> Self {
        orbist_trace::skip!(
            "<Config as Default>::default only builds an in-memory value and no transition happens"
        );
        Self {
            enabled: false,
            chain: vec![Target::CheapestSlotted],
            limits: Limits {
                prompt_bytes: 4096,
                output_bytes: 16384,
                schema_bytes: 32768,
                deadline_ms: 1500,
            },
            tiers: false,
            skills: false,
            compress: false,
            extract: false,
            prune: false,
            terse: false,
            standalone: false,
        }
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Bounds {
    pub managed: Option<Limits>,
    pub harness: Option<Limits>,
}
pub fn resolve(computer: &Config, project: &Overrides) -> Result<Config, ConfigError> {
    resolve_within(computer, project, &Bounds::default())
}
pub fn resolve_within(
    computer: &Config,
    project: &Overrides,
    bounds: &Bounds,
) -> Result<Config, ConfigError> {
    orbist_trace::skip!("Pure path containment check on caller input");
    let chain = project.chain.as_ref().unwrap_or(&computer.chain);
    if chain.last() != Some(&Target::CheapestSlotted)
        || chain.len() > 5
        || chain.iter().collect::<BTreeSet<_>>().len() != chain.len()
    {
        return Err(ConfigError::Chain);
    }
    let limits = [bounds.managed, bounds.harness].into_iter().flatten().fold(
        project.limits.unwrap_or(computer.limits),
        |l, cap| Limits {
            prompt_bytes: l.prompt_bytes.min(cap.prompt_bytes),
            output_bytes: l.output_bytes.min(cap.output_bytes),
            schema_bytes: l.schema_bytes.min(cap.schema_bytes),
            deadline_ms: l.deadline_ms.min(cap.deadline_ms),
        },
    );
    if !(1..=60000).contains(&limits.deadline_ms)
        || ![
            limits.prompt_bytes,
            limits.output_bytes,
            limits.schema_bytes,
        ]
        .into_iter()
        .all(|n| (1..=1_048_576).contains(&n))
    {
        return Err(ConfigError::Limits);
    }
    Ok(Config {
        enabled: project.enabled.unwrap_or(computer.enabled),
        chain: chain.clone(),
        limits,
        tiers: project.tiers.unwrap_or(computer.tiers),
        skills: project.skills.unwrap_or(computer.skills),
        compress: project.compress.unwrap_or(computer.compress),
        extract: project.extract.unwrap_or(computer.extract),
        prune: project.prune.unwrap_or(computer.prune),
        terse: project.terse.unwrap_or(computer.terse),
        standalone: project.standalone.unwrap_or(computer.standalone),
    })
}
fn valid_ranges(ranges: &[std::ops::Range<u32>]) -> bool {
    !ranges.is_empty()
        && ranges.iter().all(|r| !r.is_empty())
        && ranges.windows(2).all(|w| w[0].end <= w[1].start)
}
impl Question {
    fn useful(&self) -> bool {
        match self {
            Self::Choose { ids, .. } => ids.len() > 1,
            Self::Skills { ids, .. } => !ids.is_empty(),
            Self::Extract { blocks } => {
                !blocks.is_empty() && blocks.windows(2).all(|w| w[0].0 < w[1].0)
            }
        }
    }
    #[must_use]
    pub fn accepts(&self, answer: &Answer) -> bool {
        match (self, answer) {
            (Self::Choose { ids, .. }, Answer::Choice(id)) => ids.contains(id),
            (Self::Skills { ids, .. }, Answer::Skills(selected)) => {
                selected.len() <= ids.len()
                    && selected.iter().collect::<BTreeSet<_>>().len() == selected.len()
                    && selected.iter().all(|id| ids.contains(id))
            }
            (Self::Extract { blocks }, Answer::Spans(ranges)) => {
                valid_ranges(ranges)
                    && ranges.iter().all(|r| {
                        blocks
                            .binary_search_by_key(&r.start, |b| b.0)
                            .is_ok_and(|i| {
                                blocks
                                    .get(i + (r.end - r.start - 1) as usize)
                                    .is_some_and(|b| b.0 == r.end - 1)
                            })
                    })
            }
            _ => false,
        }
    }
}
pub fn decide(
    config: &Config,
    provider: &mut dyn Provider,
    question: &Question,
    remaining_ms: &mut dyn FnMut() -> u32,
    record: &mut dyn FnMut(Attempt),
) -> Option<Answer> {
    resolve(config, &Overrides::default()).ok()?;
    if !config.enabled
        || !question.useful()
        || serde_json::to_vec(question).ok()?.len() > config.limits.prompt_bytes as usize
    {
        return None;
    }
    let mut budget = config.limits.deadline_ms;
    for (index, &target) in config.chain.iter().enumerate() {
        budget = budget.min(remaining_ms());
        if budget == 0 {
            break;
        }
        let mut attempt = provider.ask(target, question, budget);
        budget = budget.min(remaining_ms());
        if attempt.target != target
            || attempt.result.as_ref().is_ok_and(|a| {
                serde_json::to_vec(a)
                    .map_or(true, |v| v.len() > config.limits.output_bytes as usize)
                    || !question.accepts(a)
            })
        {
            attempt.target = target;
            attempt.result = Err(Failure::Invalid);
        }
        if budget == 0 && attempt.result.is_ok() {
            attempt.result = Err(Failure::Timeout);
        }
        if orbist_trace::enabled() {
            let context = provider.attempt_context();
            orbist_trace::event!("system1.attempt",
                "session": context.session, "provider": target, "model": context.model,
                "decision": match question {
                    Question::Choose { .. } => "choose",
                    Question::Skills { .. } => "skills",
                    Question::Extract { .. } => "extract",
                },
                "usage": attempt.usage,
                "slot": context.slot, "attempt": index + 1, "fallback": index > 0,
                "success": attempt.result.is_ok(), "failure": attempt.result.as_ref().err(),
                "remaining_ms": budget);
        }
        let result = attempt.result.clone();
        record(attempt);
        match result {
            Ok(answer) => return Some(answer),
            Err(Failure::Revoked | Failure::Exhausted) => break,
            Err(_) => {}
        }
    }
    None
}
#[must_use]
pub fn cheapest(eligible: &[Slot]) -> Option<&Slot> {
    eligible
        .iter()
        .filter(|s| s.estimated_micros.is_some())
        .min_by_key(|s| (s.estimated_micros, &s.id))
}
#[must_use]
pub fn shortlist<'a>(
    eligible: &'a [Candidate],
    complexity: Option<Tier>,
    family: Option<&str>,
) -> Vec<&'a Candidate> {
    let mut list: Vec<_> = eligible.iter().collect();
    if family.is_some() && list.iter().any(|c| c.family.as_deref() == family) {
        list.retain(|c| c.family.as_deref() == family);
    }
    if list.iter().any(|c| Some(c.tier) == complexity) {
        list.retain(|c| Some(c.tier) == complexity);
    }
    list
}

impl Bank {
    pub fn validate(&self) -> Result<(), ConfigError> {
        let simple = |s: &str| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        };
        let mut ids = BTreeSet::new();
        if self.version != 1
            || self.skills.len() > 4096
            || self.skills.iter().any(|s| {
                !simple(&s.id)
                    || !ids.insert(&s.id)
                    || !simple(&s.category)
                    || s.description.trim().is_empty()
                    || s.description.len() > 1024
                    || s.description.contains(['/', '\\', '`'])
                    || s.description.chars().any(char::is_control)
                    || s.keywords.len() > 64
                    || !s.keywords.iter().all(|k| simple(k))
            })
        {
            return Err(ConfigError::Version);
        }
        Ok(())
    }
}
#[must_use]
pub fn select<'a>(
    bank: &'a Bank,
    prompt: &str,
    approved: Option<&[String]>,
    max_bytes: u32,
) -> Vec<&'a Skill> {
    if bank.validate().is_err() {
        return vec![];
    }
    let prompt = prompt.to_lowercase();
    let terms: BTreeSet<_> = prompt
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .collect();
    let mut ranked: Vec<_> = bank
        .skills
        .iter()
        .filter(|s| approved.is_none_or(|ids| ids.contains(&s.id)))
        .filter_map(|s| {
            let score = s
                .keywords
                .iter()
                .chain([&s.category])
                .map(|v| v.to_lowercase())
                .filter(|v| terms.contains(v.as_str()))
                .collect::<BTreeSet<_>>()
                .len();
            (score > 0).then_some((std::cmp::Reverse(score), s))
        })
        .collect();
    ranked.sort_by_key(|(rank, s)| (*rank, &s.id));
    let mut left = max_bytes as usize;
    ranked
        .into_iter()
        .filter_map(|(_, s)| {
            left = left.checked_sub(s.description.len())?;
            Some(s)
        })
        .collect()
}
#[must_use]
pub fn preset(terse: bool) -> &'static str {
    if terse {
        "Keep prose concise. Reuse existing code and standard libraries. Make the smallest complete change. Preserve explicit requirements, validation, safety and accessibility."
    } else {
        ""
    }
}
#[must_use]
pub fn estimate(text: &str) -> u64 {
    (text.len() as u64).div_ceil(4)
}
#[must_use]
pub fn savings(before: &str, delivered: &str) -> Savings {
    let before = estimate(before);
    let after = estimate(delivered);
    Savings {
        before,
        after,
        saved: before.saturating_sub(after),
    }
}
#[must_use]
pub fn net(delivery: &Savings, attempts: &[Spend]) -> Option<i128> {
    attempts.iter().try_fold(
        i128::from(delivery.before) - i128::from(delivery.after),
        |n, s| Some(n - i128::from(s.input?) - i128::from(s.output?)),
    )
}

#[test]
fn traces_validated_fallback_without_question_or_answer() {
    struct Fallback;
    impl Provider for Fallback {
        fn attempt_context(&self) -> AttemptContext<'_> {
            AttemptContext {
                session: Some("fallback-session"),
                model: Some("test-model"),
                slot: Some("test-slot"),
            }
        }

        fn ask(&mut self, target: Target, _: &Question, _: u32) -> Attempt {
            let choice = if target == Target::CheapestSlotted {
                "private-answer"
            } else {
                "private-invalid"
            };
            Attempt {
                target,
                result: Ok(Answer::Choice(choice.into())),
                usage: Spend::default(),
            }
        }
    }
    let mut events = orbist_trace::subscribe();
    let config = Config {
        enabled: true,
        chain: vec![Target::OpenRouterJev, Target::CheapestSlotted],
        ..Config::default()
    };
    let question = Question::Choose {
        subject: "private-subject".into(),
        ids: vec!["private-answer".into(), "private-other".into()],
    };
    assert_eq!(
        decide(&config, &mut Fallback, &question, &mut || 500, &mut |_| {}),
        Some(Answer::Choice("private-answer".into()))
    );
    let mut attempts = Vec::new();
    while let Ok(event) = events.try_recv() {
        assert!(!event.to_string().contains("private-"));
        if event["event"] == "system1.attempt" {
            attempts.push(event["fields"].clone());
        }
    }
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0]["provider"], "open_router_jev");
    assert_eq!(attempts[0]["failure"], "invalid");
    assert_eq!(attempts[1]["provider"], "cheapest_slotted");
    assert_eq!(attempts[1]["session"], "fallback-session");
    assert_eq!(attempts[1]["model"], "test-model");
    assert_eq!(attempts[1]["slot"], "test-slot");
    assert_eq!(attempts[1]["decision"], "choose");
    assert_eq!(attempts[1]["fallback"], true);
    assert_eq!(attempts[1]["success"], true);
}
