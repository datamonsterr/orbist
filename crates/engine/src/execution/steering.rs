use orbist_fleet::{Durable, ReplicaError};
use serde::{Deserialize, Serialize};

use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpCall {
    Prompt(String),
    Cancel,
}

impl AcpCall {
    #[must_use]
    pub fn described(&self) -> String {
        match self {
            Self::Prompt(text) => format!("session/prompt:{text}"),
            Self::Cancel => "session/cancel".to_owned(),
        }
    }
}

#[must_use]
pub fn steer_calls(concurrent: bool, text: &str) -> Vec<AcpCall> {
    let prompt = AcpCall::Prompt(text.to_owned());
    if concurrent {
        vec![prompt]
    } else {
        vec![AcpCall::Cancel, prompt]
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transcript {
    pub calls: Vec<String>,
    pub conversation: Vec<String>,
    steered: Vec<String>,
}

fn key(agent: &str) -> String {
    format!("transcript/{agent}")
}

pub fn transcript(journal: &impl Durable, agent: &str) -> Result<Transcript, ReplicaError> {
    Ok(journal::read(journal, &key(agent))?.unwrap_or_default())
}

pub fn prompt_turn(
    journal: &mut impl Durable,
    agent: &str,
    text: &str,
) -> Result<(), ReplicaError> {
    let mut held = transcript(journal, agent)?;
    held.calls
        .push(AcpCall::Prompt(text.to_owned()).described());
    held.conversation.push(text.to_owned());
    journal.record(&[journal::put(key(agent), &held)?])
}

pub fn steer_turn(
    journal: &mut impl Durable,
    agent: &str,
    steering: &str,
    text: &str,
    concurrent: bool,
) -> Result<(), ReplicaError> {
    let mut held = transcript(journal, agent)?;
    if held.steered.iter().any(|known| known == steering) {
        return Ok(());
    }
    held.steered.push(steering.to_owned());
    held.calls
        .extend(steer_calls(concurrent, text).iter().map(AcpCall::described));
    held.conversation.push(text.to_owned());
    journal.record(&[journal::put(key(agent), &held)?])?;
    orbist_trace::event!(
        "steering.applied",
        "agent": agent,
        "steering": steering,
        "concurrent": concurrent,
    );
    Ok(())
}
