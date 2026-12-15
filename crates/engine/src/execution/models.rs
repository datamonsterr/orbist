use orbist_fleet::{Durable, ReplicaError};
use serde::{Deserialize, Serialize};

use super::adapters::Harness;
use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    pub name: String,
    pub reasoning: Option<String>,
    pub speed: Option<String>,
}

impl Model {
    fn described(&self) -> String {
        let parts = [
            Some(&self.name),
            self.reasoning.as_ref(),
            self.speed.as_ref(),
        ];
        parts
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Slot {
    name: String,
    harness: Harness,
    model: Model,
    vanished: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum SlotError {
    #[error("the harness does not list that model")]
    Unlisted,
    #[error("no model is selected for this slot")]
    Unselected,
    #[error("{0} is no longer listed; choose another model")]
    Vanished(String),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

const SLOTS: &str = "slot/";

fn slot_key(slot: &str) -> String {
    format!("{SLOTS}{slot}")
}

fn listing_key(harness: Harness) -> String {
    format!("models/{}", harness as u8)
}

pub fn refresh_models(
    journal: &mut impl Durable,
    harness: Harness,
    listing: &[Model],
) -> Result<(), ReplicaError> {
    let mut changes = vec![journal::put(listing_key(harness), &listing)?];
    for slot in journal::scan::<Slot>(journal, SLOTS)? {
        if slot.harness == harness && !listing.contains(&slot.model) {
            let stale = Slot {
                vanished: true,
                ..slot
            };
            changes.push(journal::put(slot_key(&stale.name), &stale)?);
        }
    }
    journal.record(&changes)
}

pub fn select_model(
    journal: &mut impl Durable,
    slot: &str,
    harness: Harness,
    model: &Model,
) -> Result<(), SlotError> {
    let listing: Vec<Model> = journal::read(journal, &listing_key(harness))?.unwrap_or_default();
    if !listing.contains(model) {
        orbist_trace::event!("model.unlisted", "slot": slot, "harness": harness, "model": model.name);
        return Err(SlotError::Unlisted);
    }
    let chosen = Slot {
        name: slot.to_owned(),
        harness,
        model: model.clone(),
        vanished: false,
    };
    journal.record(&[journal::put(slot_key(slot), &chosen)?])?;
    orbist_trace::event!("model.selected", "slot": slot, "harness": harness, "model": model.name);
    Ok(())
}

pub fn launch_model(journal: &impl Durable, slot: &str) -> Result<Model, SlotError> {
    let chosen: Slot = journal::read(journal, &slot_key(slot))?.ok_or(SlotError::Unselected)?;
    if chosen.vanished {
        Err(SlotError::Vanished(chosen.model.described()))
    } else {
        Ok(chosen.model)
    }
}
