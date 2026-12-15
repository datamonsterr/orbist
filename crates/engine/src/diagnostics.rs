pub use orbist_store::{DiagnosticEvent, EventKind as Event};
use std::collections::BTreeSet;

pub struct FreezeRecorder {
    threshold: u64,
    last: Option<u64>,
    stalls: Vec<u64>,
    limit: usize,
    dropped: usize,
}

impl FreezeRecorder {
    #[must_use]
    pub fn new(limit: usize, threshold: u64) -> Self {
        Self {
            threshold,
            last: None,
            stalls: Vec::with_capacity(limit),
            limit,
            dropped: 0,
        }
    }

    pub fn heartbeat(&mut self, now: u64) {
        if let Some(last) = self.last.replace(now) {
            let gap = now.saturating_sub(last);
            if gap >= self.threshold {
                if self.stalls.len() < self.limit {
                    self.stalls.push(gap);
                } else {
                    self.dropped = self.dropped.saturating_add(1);
                }
            }
        }
    }

    #[must_use]
    pub fn stalls(&self) -> &[u64] {
        &self.stalls
    }

    #[must_use]
    pub fn dropped(&self) -> usize {
        self.dropped
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Issue {
    Malformed,
    Unsupported(u64),
}

#[derive(Debug, Default)]
pub struct Corpus {
    pub events: Vec<DiagnosticEvent>,
    pub issues: Vec<(usize, Issue)>,
}

#[derive(Default)]
pub struct Comparison {
    pub found: Vec<u64>,
    pub missing: Vec<u64>,
    pub duplicates: Vec<u64>,
}

impl Corpus {
    #[must_use]
    pub fn read(lines: &str) -> Self {
        let mut corpus = Self::default();
        for (index, line) in lines.lines().enumerate() {
            let value = serde_json::from_str::<serde_json::Value>(line).unwrap_or_default();
            let issue = match value["version"].as_u64() {
                Some(1) => match serde_json::from_value(value) {
                    Ok(event) => {
                        corpus.events.push(event);
                        continue;
                    }
                    Err(_) => Issue::Malformed,
                },
                Some(other) => Issue::Unsupported(other),
                None => Issue::Malformed,
            };
            corpus.issues.push((index + 1, issue));
        }
        corpus
    }

    pub fn export(&self) -> Result<String, serde_json::Error> {
        let mut lines = String::new();
        for event in &self.events {
            lines.push_str(&serde_json::to_string(event)?);
            lines.push('\n');
        }
        Ok(lines)
    }

    pub fn replay<T>(
        &self,
        start: u64,
        seed: u64,
        mut decide: impl FnMut(u64, u64, &DiagnosticEvent) -> T,
    ) -> Vec<T> {
        let origin = self.events.first().map_or(0, |event| event.at);
        self.events
            .iter()
            .map(|event| {
                decide(
                    start.saturating_add(event.at.saturating_sub(origin)),
                    seed,
                    event,
                )
            })
            .collect()
    }

    #[must_use]
    pub fn compare(&self, kind: Event, expected: &[u64]) -> Comparison {
        let mut result = Comparison::default();
        let mut seen = BTreeSet::new();
        for event in self.events.iter().filter(|event| event.kind == kind) {
            if seen.insert(event.id) {
                result.found.push(event.id);
            } else {
                result.duplicates.push(event.id);
            }
        }
        result.missing = expected
            .iter()
            .copied()
            .filter(|id| !seen.contains(id))
            .collect();
        result
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Score {
    pub correct: usize,
    pub compared: usize,
    pub missing: usize,
    pub stale: usize,
}

pub fn evaluate<T: Eq>(
    revision: u64,
    labels: impl IntoIterator<Item = (T, Option<(u64, T)>)>,
) -> Score {
    let mut score = Score::default();
    for (prediction, label) in labels {
        match label {
            None => score.missing += 1,
            Some((version, _)) if version != revision => score.stale += 1,
            Some((_, value)) => {
                score.compared += 1;
                score.correct += usize::from(prediction == value);
            }
        }
    }
    score
}
