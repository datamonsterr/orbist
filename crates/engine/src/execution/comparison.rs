use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journey {
    pub arguments: Value,
    pub expected: Value,
}

#[derive(Debug, thiserror::Error)]
pub enum RecordingError {
    #[error("the recording is empty or has a different row count")]
    Missing,
    #[error("row {0} of the recording does not match its input")]
    Diverged(usize),
    #[error(transparent)]
    Invalid(#[from] serde_json::Error),
}

pub struct Candidate<'a> {
    pub name: &'a str,
    pub size: usize,
    pub run: &'a dyn Fn(&Value) -> Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap<'a> {
    pub candidate: &'a str,
    pub row: usize,
    pub expected: Value,
    pub actual: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison<'a> {
    pub kept: Option<&'a str>,
    pub gaps: Vec<Gap<'a>>,
}

pub fn recorded(inputs: &str, cases: &str) -> Result<Vec<Journey>, RecordingError> {
    let count = inputs.lines().count();
    if count == 0 || count != cases.lines().count() {
        return Err(RecordingError::Missing);
    }
    inputs
        .lines()
        .zip(cases.lines())
        .enumerate()
        .map(|(index, (input, case))| {
            let input: Value = serde_json::from_str(input)?;
            let case: Value = serde_json::from_str(case)?;
            let matching = case["fn"] == input["fn"] && case["args"] == input["args"];
            match case.get("ok").filter(|_| matching) {
                Some(expected) => Ok(Journey {
                    arguments: input["args"].clone(),
                    expected: expected.clone(),
                }),
                None => Err(RecordingError::Diverged(index + 1)),
            }
        })
        .collect()
}

#[must_use]
pub fn compare<'a>(journeys: &[Journey], candidates: &[Candidate<'a>]) -> Comparison<'a> {
    let mut gaps = Vec::new();
    let mut passing = Vec::new();
    for candidate in candidates {
        let before = gaps.len();
        for (index, journey) in journeys.iter().enumerate() {
            let actual = (candidate.run)(&journey.arguments);
            if actual != journey.expected {
                gaps.push(Gap {
                    candidate: candidate.name,
                    row: index + 1,
                    expected: journey.expected.clone(),
                    actual,
                });
            }
        }
        if gaps.len() == before && !journeys.is_empty() {
            passing.push((candidate.size, candidate.name));
        }
    }
    Comparison {
        kept: passing.into_iter().min().map(|(_, name)| name),
        gaps,
    }
}
