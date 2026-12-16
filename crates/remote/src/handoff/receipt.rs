use super::{
    HandoffError, HandoffManifest, HandoffRefusal, VerifiedPack, hex_valid, invalid, sha256_hex,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Planned,
    Prepared,
    Bound,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version: u32,
    fingerprint: String,
    marker: Option<String>,
    phase: Phase,
}

pub struct Receipt {
    stored: Stored,
    manifest_digest: String,
}

fn digest(value: impl Serialize) -> Result<String, HandoffError> {
    orbist_trace::skip!(
        "digest handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    serde_json::to_vec(&value)
        .map(|bytes| sha256_hex(&bytes))
        .map_err(|_| invalid("Cannot encode handoff evidence."))
}

impl Receipt {
    pub fn load_or_reserve(
        key: &str,
        frame: &serde_json::Value,
        manifest: &HandoffManifest,
        saved: Option<&[u8]>,
    ) -> Result<Self, HandoffError> {
        orbist_trace::skip!(
            "Receipt::load_or_reserve is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        manifest.validate()?;
        if key.trim().is_empty() {
            return Err(invalid("Missing handoff key."));
        }
        let mut frame = frame.clone();
        frame
            .as_object_mut()
            .ok_or_else(|| invalid("Handoff frame must be an object."))?
            .remove("reqId");
        let manifest_digest = digest(manifest)?;
        let fingerprint = digest((key, frame, &manifest_digest))?;
        let stored = if let Some(bytes) = saved {
            let stored: Stored =
                serde_json::from_slice(bytes).map_err(|_| invalid("Malformed handoff receipt."))?;
            let evidence = match stored.phase {
                Phase::Planned => stored.marker.is_none(),
                Phase::Prepared | Phase::Bound => {
                    stored.marker.as_deref().is_some_and(|m| hex_valid(m, 64))
                }
            };
            if stored.version != 1 || !hex_valid(&stored.fingerprint, 64) || !evidence {
                return Err(invalid("Invalid handoff receipt."));
            }
            if stored.fingerprint != fingerprint {
                return Err(HandoffError::new(
                    HandoffRefusal::KeyConflict,
                    "Handoff key reused with different arguments.",
                ));
            }
            stored
        } else {
            Stored {
                version: 1,
                fingerprint,
                marker: None,
                phase: Phase::Planned,
            }
        };
        Ok(Self {
            stored,
            manifest_digest,
        })
    }
    pub fn encode(&self) -> Result<Vec<u8>, HandoffError> {
        orbist_trace::skip!(
            "Receipt::encode is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        serde_json::to_vec(&self.stored).map_err(|_| invalid("Cannot encode handoff receipt."))
    }
    #[must_use]
    pub fn phase(&self) -> Phase {
        orbist_trace::skip!(
            "Receipt::phase is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
        );
        self.stored.phase
    }
    pub fn prepare(&mut self, pack: &VerifiedPack, marker: &str) -> Result<(), HandoffError> {
        orbist_trace::skip!(
            "Receipt::prepare is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        if self.phase() != Phase::Planned
            || !hex_valid(marker, 64)
            || digest(pack.manifest())? != self.manifest_digest
        {
            return Err(invalid("Invalid handoff preparation."));
        }
        self.stored.marker = Some(marker.to_owned());
        self.stored.phase = Phase::Prepared;
        Ok(())
    }
    pub fn bind(&mut self, marker: &str) -> Result<bool, HandoffError> {
        orbist_trace::skip!(
            "Receipt::bind only constructs a handoff pack handling value with no transition to record"
        );
        if self.stored.marker.as_deref() != Some(marker) {
            return Err(invalid("Handoff binding marker mismatch."));
        }
        let changed = self.phase() == Phase::Prepared;
        self.stored.phase = Phase::Bound;
        Ok(changed)
    }
}
