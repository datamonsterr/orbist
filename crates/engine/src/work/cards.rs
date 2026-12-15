use std::collections::BTreeMap;

use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{PeerIdentity, Refusal};
use serde::{Deserialize, Serialize};

use super::{SteerError, authorize};
use crate::journal;

const CARD: &str = "card/";
const SEEN: &str = "card-seen/";
const DECIDED: &str = "card-decision/";
const WITHHELD: &str = "card-withheld/";

#[derive(Debug, thiserror::Error)]
pub enum CardError {
    #[error("stale")]
    Stale,
    #[error("{0}")]
    Withheld(String),
    #[error(transparent)]
    Sender(#[from] SteerError),
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub id: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardDecision {
    pub card: Card,
    pub answer: String,
}

fn commit<V: Serialize>(home: &mut Coordinator, key: String, value: &V) -> Result<(), CardError> {
    let change = journal::put(key, value)?;
    Ok(home.commit_with(None, &[change])?)
}

pub fn publish_card(home: &mut Coordinator, card: &Card) -> Result<(), CardError> {
    commit(home, format!("{CARD}{}", card.id), card)
}

pub fn withhold_cards(
    home: &mut Coordinator,
    viewer: &PeerIdentity,
    reason: &str,
) -> Result<(), CardError> {
    let key = format!("{WITHHELD}{}", viewer.node_key.0);
    commit(home, key, &reason)
}

fn admit(home: &Coordinator, viewer: &PeerIdentity) -> Result<(), CardError> {
    authorize(home, viewer)?;
    match journal::get::<String>(home, &format!("{WITHHELD}{}", viewer.node_key.0))? {
        Some(reason) => Err(CardError::Withheld(reason)),
        None => Ok(()),
    }
}

fn receipts(
    home: &Coordinator,
    viewer: &PeerIdentity,
) -> Result<BTreeMap<String, u64>, ReplicaError> {
    Ok(journal::get(home, &format!("{SEEN}{}", viewer.node_key.0))?.unwrap_or_default())
}

pub fn seen_card(
    home: &mut Coordinator,
    viewer: &PeerIdentity,
    card: &Card,
) -> Result<(), CardError> {
    admit(home, viewer)?;
    let mut seen = receipts(home, viewer)?;
    let revision = seen.entry(card.id.clone()).or_default();
    *revision = card.revision.max(*revision);
    commit(home, format!("{SEEN}{}", viewer.node_key.0), &seen)
}

pub fn seen_cards(home: &Coordinator, viewer: &PeerIdentity) -> Result<Vec<Card>, ReplicaError> {
    Ok(receipts(home, viewer)?
        .into_iter()
        .map(|(id, revision)| Card { id, revision })
        .collect())
}

pub fn unread_cards(home: &Coordinator, viewer: &PeerIdentity) -> Result<Vec<Card>, ReplicaError> {
    let seen = receipts(home, viewer)?;
    let mut cards = journal::list::<Card>(home, CARD)?;
    cards.retain(|card| seen.get(&card.id).is_none_or(|read| *read < card.revision));
    Ok(cards)
}

pub fn answer_card(
    home: &mut Coordinator,
    viewer: &PeerIdentity,
    card: &Card,
    answer: &str,
) -> Result<CardDecision, CardError> {
    admit(home, viewer)?;
    let key = format!("{DECIDED}{}/{:020}", card.id, card.revision);
    if let Some(decided) = journal::get(home, &key)? {
        return Ok(decided);
    }
    let current: Option<Card> = journal::get(home, &format!("{CARD}{}", card.id))?;
    if current.as_ref() != Some(card) {
        return Err(CardError::Stale);
    }
    let decision = CardDecision {
        card: card.clone(),
        answer: answer.to_owned(),
    };
    commit(home, key, &decision)?;
    Ok(decision)
}

pub fn card_decisions(home: &Coordinator) -> Result<Vec<CardDecision>, ReplicaError> {
    journal::list(home, DECIDED)
}
