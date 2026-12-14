pub use orbist_fleet::{AttemptId, TurnEvidence};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub name: String,
    pub supports_resume: bool,
    pub may_reconstruct: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub exact_resume: bool,
    pub facts: Vec<String>,
    pub gaps: Vec<String>,
}

#[must_use]
pub fn reconstruct(
    evidence: &TurnEvidence,
    provider: &Provider,
    available_artifacts: &[String],
) -> Option<Context> {
    if !provider.may_reconstruct {
        return None;
    }
    let exact_resume = provider.supports_resume
        && evidence
            .provider_session
            .as_deref()
            .and_then(|session| session.split_once('/'))
            .is_some_and(|(owner, _)| owner == provider.name);
    let (present, missing): (Vec<String>, Vec<String>) = evidence
        .artifacts
        .iter()
        .cloned()
        .partition(|artifact| available_artifacts.contains(artifact));
    let facts = std::iter::once(&evidence.objective)
        .chain(&evidence.acceptance)
        .chain(&evidence.completed)
        .chain(&evidence.tool_results)
        .cloned()
        .chain(present)
        .collect();
    let mut gaps = missing;
    if !exact_resume {
        gaps.push("provider session".to_owned());
    }
    Some(Context {
        exact_resume,
        facts,
        gaps,
    })
}
