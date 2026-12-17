use orbist_fleet::Durable;
use serde::{Deserialize, Serialize};

use super::{
    ReleaseChannel, UpdateError, load,
    manifest::{Change, ReleaseManifest},
};
use crate::journal;

const NOTES_PATH: &str = "docs/whats-new/";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Upgrade {
    pub version: String,
    pub channel: ReleaseChannel,
    pub highlights: Vec<Change>,
    pub changes: usize,
    pub notes_url: String,
}

impl Upgrade {
    #[must_use]
    pub fn from_manifest(manifest: &ReleaseManifest) -> Self {
        let highlights = manifest
            .highlights
            .iter()
            .filter_map(|id| manifest.changes.iter().find(|change| change.id == *id))
            .cloned()
            .collect();
        Self {
            version: manifest.version.clone(),
            channel: manifest.channel,
            highlights,
            changes: manifest.changes.len(),
            notes_url: manifest.release_notes_url.clone(),
        }
    }

    #[must_use]
    pub fn docs_url(&self, page: &str) -> String {
        let base = self
            .notes_url
            .strip_suffix(NOTES_PATH)
            .unwrap_or(&self.notes_url);
        format!("{}/{}/", base.trim_end_matches('/'), page.trim_matches('/'))
    }
}

fn key(name: &str, profile: &str) -> String {
    format!("updates/seen/{name}/{profile}")
}

pub fn whats_new(
    journal: &impl Durable,
    name: &str,
    profile: &str,
) -> Result<Option<Upgrade>, UpdateError> {
    let dismissed: Vec<String> = journal::read(journal, &key(name, profile))?.unwrap_or_default();
    Ok(load(journal, name)?
        .history
        .pop()
        .filter(|upgrade| !dismissed.contains(&upgrade.version)))
}

pub fn dismiss_whats_new(
    journal: &mut impl Durable,
    name: &str,
    profile: &str,
) -> Result<(), UpdateError> {
    let Some(upgrade) = whats_new(journal, name, profile)? else {
        return Ok(());
    };
    let key = key(name, profile);
    let mut dismissed: Vec<String> = journal::read(journal, &key)?.unwrap_or_default();
    dismissed.push(upgrade.version);
    journal.record(&[journal::put(key, &dismissed)?])?;
    Ok(())
}
