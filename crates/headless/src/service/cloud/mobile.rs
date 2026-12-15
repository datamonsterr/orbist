use super::{CloudView, Reply, Request, Result, Runtime, checked, put};
use orbist_fleet::Coordinator;

const UNAUTHORIZED: &str = "Recheck the paired device and current grants";
const KEY: &str = "personal-cloud/mobile";

impl Runtime {
    pub(super) fn mobile_change(
        &mut self,
        home: &mut Coordinator,
        view: &CloudView,
        request: &Request,
    ) -> Result<Reply> {
        let (authority, epoch) = self.mobile.as_mut().ok_or(UNAUTHORIZED)?;
        let now = crate::view::millis() / 1000;
        match request {
            Request::ApproveDevice(change) => {
                let approval = checked(view, change)?;
                let (device, challenge) = self
                    .challenges
                    .get(&approval.challenge)
                    .ok_or(UNAUTHORIZED)?;
                if *device != approval.device {
                    return Err(UNAUTHORIZED);
                }
                authority
                    .approve("local", challenge, true, now)
                    .map_err(|_| UNAUTHORIZED)?;
            }
            Request::RevokeDevice(change) => {
                let id = *checked(view, change)?;
                let device = self.mobile_devices.get(&id).ok_or(UNAUTHORIZED)?;
                authority.revoke(device);
                self.challenges.retain(|_, (peer, _)| *peer != id);
                self.phones.remove(&id);
            }
            Request::QueueMobile(change) => {
                let id = *checked(view, change)?;
                if !self.phones.contains_key(&id) {
                    return Err(UNAUTHORIZED);
                }
                let mut phones = self.phones.values_mut().collect::<Vec<_>>();
                authority
                    .replay(&mut phones, *epoch, now, |updated| {
                        let write =
                            put(KEY.into(), view.revision, updated).map_err(anyhow::Error::msg)?;
                        home.commit_with(None, &[write])
                            .map_err(|_| anyhow::anyhow!(UNAUTHORIZED))
                    })
                    .map_err(|_| UNAUTHORIZED)?;
                return Ok(Reply::Done);
            }
            _ => return Err(UNAUTHORIZED),
        }
        home.commit_with(None, &[put(KEY.into(), view.revision, authority)?])
            .map_err(|_| UNAUTHORIZED)?;
        Ok(Reply::Done)
    }
}
