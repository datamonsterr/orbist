use crate::{CheckpointError, Durable, Package, RECOVERY_TARGET, TurnEvidence, receive};
use orbist_domain::recovery::{EffectDecision, EffectOutcome, recover_effect};
use sha2::{Digest, Sha256};

#[derive(Default)]
pub struct Backup {
    destination: Option<String>,
    uploaded: Option<[u8; 32]>,
}
pub struct Copy {
    destination: String,
    pub evidence: TurnEvidence,
    pub package: Option<Package>,
    digest: [u8; 32],
}
pub struct Rebuilt {
    pub evidence: TurnEvidence,
    pub gaps: Vec<String>,
    pub effect: EffectDecision,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    Turn,
    Sleep,
}
pub struct CaptureStatus {
    pub boundary: Boundary,
    pub recoverable_lag: u64,
    pub cloud_lag: Option<u64>,
    pub missed: bool,
}
fn invalid() -> CheckpointError {
    CheckpointError::Invalid("invalid cloud checkpoint or destination".into())
}
fn validate(destination: &str) -> Result<(), CheckpointError> {
    if destination.trim().is_empty() || destination.len() > 256 {
        return Err(invalid());
    }
    Ok(())
}
impl Backup {
    pub fn consent(&mut self, destination: Option<&str>) -> Result<(), CheckpointError> {
        if let Some(d) = destination {
            validate(d)?;
        }
        self.destination = destination.map(str::to_owned);
        self.uploaded = None;
        Ok(())
    }
    pub fn prepare(&self, destination: &str, p: &Package) -> Result<Copy, CheckpointError> {
        validate(destination)?;
        let mut copy = Copy {
            destination: destination.to_owned(),
            evidence: p.checkpoint.evidence.clone(),
            package: (self.destination.as_deref() == Some(destination)).then(|| p.clone()),
            digest: [0; 32],
        };
        copy.digest = copy.hash()?;
        Ok(copy)
    }
    pub fn capture(
        &mut self,
        boundary: Boundary,
        destination: &str,
        p: &Package,
        edited: u64,
        standby: u64,
        upload: impl FnOnce(&Copy) -> Result<u64, CheckpointError>,
    ) -> Result<CaptureStatus, CheckpointError> {
        let copy = self.prepare(destination, p)?;
        let mut normalized = self.prepare(destination, p)?;
        if let Some(package) = normalized.package.as_mut() {
            package.checkpoint.captured_at = 0;
        }
        let digest = normalized.hash()?;
        let mut lag = standby.checked_sub(edited).ok_or_else(invalid)?;
        let mut cloud_lag = None;
        if self.uploaded != Some(digest) {
            let elapsed = upload(&copy)?.checked_sub(edited).ok_or_else(invalid)?;
            self.uploaded = Some(digest);
            cloud_lag = Some(elapsed);
            if copy.package.is_some() {
                lag = lag.min(elapsed);
            }
        }
        Ok(CaptureStatus {
            boundary,
            recoverable_lag: lag,
            cloud_lag,
            missed: lag > RECOVERY_TARGET.as_secs(),
        })
    }
}
impl Copy {
    fn hash(&self) -> Result<[u8; 32], CheckpointError> {
        let encoded = serde_json::to_vec(&(&self.destination, &self.evidence, &self.package))
            .map_err(|_| invalid())?;
        Ok(Sha256::digest(encoded).into())
    }
    pub fn restore_into(
        &self,
        destination: &str,
        target: &mut impl Durable,
    ) -> Result<(), CheckpointError> {
        if self.destination != destination || self.digest != self.hash()? {
            return Err(invalid());
        }
        receive(target, self.package.as_ref().ok_or_else(invalid)?)
    }
    pub fn rebuild(
        &self,
        permitted: bool,
        artifacts: &[String],
        outcome: EffectOutcome,
    ) -> Result<Rebuilt, CheckpointError> {
        if !permitted || self.digest != self.hash()? {
            return Err(invalid());
        }
        let mut evidence = self.evidence.clone();
        evidence.provider_session = None;
        let mut gaps = vec!["session".to_owned()];
        evidence.artifacts.retain(|artifact| {
            if artifacts.contains(artifact) {
                true
            } else {
                gaps.push(artifact.clone());
                false
            }
        });
        Ok(Rebuilt {
            evidence,
            gaps,
            effect: recover_effect(outcome),
        })
    }
}
