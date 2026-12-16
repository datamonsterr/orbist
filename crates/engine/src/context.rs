use orbist_fleet::TurnEvidence;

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

// Portable handoffs use one token per UTF-8 byte and leave room for tools and work.
const HISTORY_CAP: usize = 64_000;

#[derive(Debug)]
pub(crate) struct Handoff {
    pub prompt: String,
    pub omitted: Vec<String>,
}

pub(crate) fn handoff(evidence: &TurnEvidence, new_prompt: &str, window: Option<usize>) -> Handoff {
    let window = window.unwrap_or(128_000);
    let reserve = window.div_ceil(4).max(16_000).min(window.div_ceil(2));
    let start = format!(
        "Original ask\n{}\n\nPrior work (reference only)\n",
        evidence.objective
    );
    let end = format!("\nNew prompt\n{new_prompt}");
    let available = window - reserve;
    let required = start.len() + end.len();
    let budget = HISTORY_CAP.min(available.saturating_sub(required));

    let mut items = Vec::new();
    for (kind, entries) in [
        ("Turn", &evidence.completed),
        ("Outcome", &evidence.tool_results),
    ] {
        for (i, body) in entries.iter().enumerate() {
            let label = format!("{kind} {}", i + 1);
            items.push((label, body, false));
        }
    }
    let cost = |label: &str, body: &str| label.len() + body.len() + 3;
    let total = items
        .iter()
        .map(|(label, body, _)| cost(label, body))
        .sum::<usize>();
    // Upper bound for three numbered references plus a count, including separators.
    let mut left = if total > budget {
        let digits = items.len().to_string().len();
        budget
            .saturating_sub("Left out: Outcome , Outcome , Outcome  and  more\n".len() + 4 * digits)
    } else {
        budget
    };
    let turns = evidence.completed.len();
    let recent = turns.saturating_sub(2);
    for i in (recent..turns)
        .rev()
        .chain((turns..items.len()).rev())
        .chain((0..recent).rev())
    {
        let (label, body, keep) = &mut items[i];
        if let Some(rest) = left.checked_sub(cost(label, body)) {
            *keep = true;
            left = rest;
        }
    }
    let mut result = Handoff {
        prompt: start,
        omitted: Vec::new(),
    };
    for (label, body, keep) in items {
        if keep {
            result.prompt.push_str(&label);
            result.prompt.push_str(": ");
            result.prompt.push_str(body);
            result.prompt.push('\n');
        } else {
            result.omitted.push(label);
        }
    }
    if !result.omitted.is_empty() {
        let shown = result.omitted.len().min(3);
        result.prompt.push_str("Left out: ");
        result.prompt.push_str(&result.omitted[..shown].join(", "));
        if shown < result.omitted.len() {
            result.prompt.push_str(" and ");
            result
                .prompt
                .push_str(&(result.omitted.len() - shown).to_string());
            result.prompt.push_str(" more");
        }
        result.prompt.push('\n');
    }
    if result.prompt.len() + end.len() > available {
        result
            .prompt
            .push_str("Context budget exceeded. Original ask and new prompt kept in full.\n");
    }
    result.prompt.push_str(&end);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbist_domain::tasks::AttemptId;

    fn history() -> TurnEvidence {
        TurnEvidence {
            attempt: AttemptId("task".into()),
            objective: "publish".into(),
            acceptance: vec![],
            completed: vec!["old".repeat(100), "second".into(), "third".into()],
            tool_results: vec!["build failed".into()],
            provider_session: None,
            artifacts: vec![],
        }
    }

    #[test]
    fn empty_history_has_no_omissions() {
        let mut history = history();
        history.completed.clear();
        history.tool_results.clear();
        let result = handoff(&history, "continue", None);
        assert_eq!(result.omitted, Vec::<String>::new());
        assert_eq!(
            result.prompt,
            "Original ask\npublish\n\nPrior work (reference only)\n\nNew prompt\ncontinue"
        );
    }

    #[test]
    fn multibyte_turn_fits_exactly_or_is_omitted_whole() {
        let mut history = history();
        let turn = "測試🧪".repeat(20);
        history.completed = vec![turn.clone()];
        history.tool_results.clear();
        let expected = format!(
            "Original ask\npublish\n\nPrior work (reference only)\nTurn 1: {turn}\n\nNew prompt\n繼續🚀"
        );
        let window = 2 * expected.len();
        assert_eq!(handoff(&history, "繼續🚀", Some(window)).prompt, expected);
        let short = handoff(&history, "繼續🚀", Some(window - 1));
        assert_eq!(short.omitted, ["Turn 1"]);
        assert!(!short.prompt.contains('測'));
        assert!(short.prompt.ends_with("繼續🚀"));
        assert!(short.prompt.len() < expected.len());
    }

    #[test]
    fn oversized_outcome_does_not_displace_fitting_turns() {
        let mut history = history();
        history.tool_results = vec!["verbose".repeat(20_000)];
        let result = handoff(&history, "retry", Some(128_000));
        assert_eq!(result.omitted, ["Outcome 1"]);
        assert!(!result.prompt.contains("verbose"));
        assert!(
            result
                .prompt
                .contains("Turn 3: third\nLeft out: Outcome 1\n")
        );
    }

    #[test]
    fn oversized_ask_warns_and_keeps_even_a_short_new_prompt() {
        let mut history = history();
        history.objective = "大".repeat(201);
        let result = handoff(&history, "go", Some(600));
        assert!(result.prompt.contains(&history.objective));
        assert!(result.prompt.contains("budget exceeded"));
        assert!(result.prompt.ends_with("New prompt\ngo"));
        assert_eq!(result.omitted, ["Turn 1", "Turn 2", "Turn 3", "Outcome 1"]);
    }

    #[test]
    fn newest_turns_and_outcomes_displace_oldest_first() {
        let result = handoff(&history(), "retry", Some(600));
        assert_eq!(result.omitted, ["Turn 1"]);
        assert!(result.prompt.contains("Left out: Turn 1"));
        assert!(!result.prompt.contains("old"));
        assert!(result.prompt.contains("second"));
        assert!(result.prompt.contains("third"));
        assert!(result.prompt.contains("build failed"));
        assert!(result.prompt.len() <= 300);
    }

    #[test]
    fn recent_turns_then_outcomes_take_priority_over_older_turns() {
        let mut history = history();
        history.completed = vec!["a".repeat(100), "b".repeat(100), "c".repeat(100)];
        history.tool_results = vec!["d".repeat(100)];
        assert_eq!(handoff(&history, "retry", Some(1000)).omitted, ["Turn 1"]);
        assert_eq!(
            handoff(&history, "retry", Some(800)).omitted,
            ["Turn 1", "Outcome 1"]
        );
    }

    #[test]
    fn mandatory_text_survives_overflow() {
        let mut history = history();
        history.objective = "作業".repeat(80);
        let new = "追加".repeat(80);
        let result = handoff(&history, &new, Some(600));
        assert!(result.prompt.contains(&history.objective));
        assert!(result.prompt.ends_with(&new));
        assert!(result.prompt.contains("budget exceeded"));
        assert_eq!(result.omitted, ["Turn 1", "Turn 2", "Turn 3", "Outcome 1"]);
    }

    #[test]
    fn unknown_window_reserves_a_quarter_of_128k_bytes() {
        let new = "x".repeat(95_700);
        let result = handoff(&history(), &new, None);
        assert_eq!(result.omitted, ["Turn 1"]);
        assert!(result.prompt.ends_with(&new));
        assert!(result.prompt.len() <= 96_000);
        assert_eq!(
            result.prompt,
            handoff(&history(), &new, Some(128_000)).prompt
        );
    }
}
