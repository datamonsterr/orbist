use super::{CloudView, Id, Preview, Reply, RestoreRequest, Result};
use orbist_cloud::{HighWater, Pin, PrivateKey, Reason};
use orbist_engine::personal_cloud::{Confirmed, Recovery};
use std::path::PathBuf;

pub struct Unlocked {
    key: PrivateKey,
    proof: Id,
    copy: Confirmed,
    workspace: Id,
    destination: Id,
    recovery: Recovery,
    staged: Option<(Preview, [u8; 32])>,
}

fn handle(bytes: [u8; 8]) -> std::result::Result<Id, Reason> {
    Id::new(u64::from_be_bytes(bytes) >> 1)
}

impl Unlocked {
    pub fn new(
        pin: Pin,
        key: PrivateKey,
        copy: Confirmed,
        destination: Id,
        path: PathBuf,
    ) -> std::result::Result<Self, Reason> {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).map_err(|_| Reason::Unavailable)?;
        Ok(Self {
            key,
            proof: handle(bytes)?,
            copy,
            workspace: pin.workspace,
            destination,
            recovery: Recovery::new(path, pin),
            staged: None,
        })
    }

    pub fn guarded(
        pin: Pin,
        key: PrivateKey,
        copy: Confirmed,
        destination: Id,
        path: PathBuf,
        marks: HighWater,
    ) -> std::result::Result<Self, Reason> {
        let mut unlocked = Self::new(pin, key, copy, destination, path.clone())?;
        unlocked.recovery = Recovery::with_marks(path, pin, marks);
        Ok(unlocked)
    }

    #[must_use]
    pub fn proof(&self) -> Id {
        self.proof
    }

    pub(super) fn preview(&mut self, view: &CloudView, request: &RestoreRequest) -> Result<Reply> {
        let last = view.sync.last.ok_or("No confirmed copy")?;
        if self.workspace != view.workspace
            || self.proof != request.proof
            || Id::new(last.0) != Ok(request.copy)
        {
            return Err("Unlock this workspace's confirmed copy");
        }
        self.staged = None;
        let copy = self
            .recovery
            .preview_restore(&self.copy, &self.key, crate::phone::now() / 1000)
            .map_err(|_| "Cannot verify this copy or prepare the destination")?;
        if (copy.revision, copy.confirmed_at) != last {
            self.recovery.cancel();
            return Err("Review the latest confirmed copy");
        }
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&copy.id[..8]);
        let preview = Preview {
            id: handle(bytes).map_err(|_| "Request a new preview")?,
            workspace: copy.workspace,
            revision: copy.revision,
            confirmed_at: copy.confirmed_at,
            destination: self.destination,
            local_bytes_at_risk: copy.local_bytes_at_risk as u64,
        };
        self.staged = Some((preview.clone(), copy.id));
        Ok(Reply::RecoveryPreview(preview))
    }

    pub(super) fn confirm(&mut self, view: &CloudView, id: Id) -> Result<Reply> {
        let (_, token) = self
            .staged
            .take_if(|(preview, _)| {
                preview.id == id
                    && preview.workspace == view.workspace
                    && Some((preview.revision, preview.confirmed_at)) == view.sync.last
            })
            .ok_or("Review the latest confirmed copy")?;
        self.recovery
            .confirm_restore(token, &self.key, crate::phone::now() / 1000)
            .map(Reply::Restored)
            .map_err(|_| "The preview expired or local data changed. Review recovery again")
    }
}

#[cfg(test)]
mod tests;
