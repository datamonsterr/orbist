use super::{
    CloudView, Id, Reply, Request, Resource, Result, Runtime, checked, put,
    vault::{Member, random_id},
};
use orbist_cloud::Recipient;
use orbist_fleet::Coordinator;
use orbist_mobile::outbox::{Authority, Challenge, Grants, Outbox};

const UNAUTHORIZED: &str = "Recheck the paired device and current grants";
const KEY: &str = "personal-cloud/mobile";
pub(super) const WRITER: &str = "writer";

impl Runtime {
    fn check_candidate(&self, device: Id, public_key: &str, target: &str) -> Result<()> {
        orbist_trace::skip!(
            "Checks bound recipient and device id against private membership history"
        );
        if matches!(target, "" | "." | "..") || target.contains(['/', '\\', ':']) {
            return Err(UNAUTHORIZED);
        }
        if self.vault.is_some() {
            let recipient: Recipient =
                serde_json::from_str(public_key).map_err(|_| UNAUTHORIZED)?;
            if self.members.iter().any(|known| {
                known.id == device || known.recipient == recipient || known.name == target
            }) {
                return Err(UNAUTHORIZED);
            }
        }
        Ok(())
    }

    pub fn offer_device(
        &mut self,
        device: Id,
        public_key: &str,
        role: &str,
        target: &str,
        expires: u64,
    ) -> Result<Id> {
        orbist_trace::skip!("Challenge payloads contain private device details");
        self.check_candidate(device, public_key, target)?;
        let (authority, _) = self.mobile.as_mut().ok_or(UNAUTHORIZED)?;
        let mut next = authority.clone();
        let challenge = next
            .challenge(public_key, role, target, expires)
            .map_err(|_| UNAUTHORIZED)?;
        let id = random_id().map_err(|_| UNAUTHORIZED)?;
        let mut challenges = self.challenges.clone();
        challenges.insert(id, (device, challenge));
        if let Some(vault) = &self.vault {
            vault.save_authority(&next).map_err(|_| UNAUTHORIZED)?;
            vault
                .save_challenges(&challenges)
                .map_err(|_| UNAUTHORIZED)?;
        }
        *authority = next;
        self.challenges = challenges;
        Ok(id)
    }

    fn admit(&mut self, next: &mut Authority, device: Id, challenge: &Challenge) -> Result<()> {
        let now = crate::view::millis() / 1000;
        self.check_candidate(device, &challenge.public_key, &challenge.target)?;
        let (vault, sync) = (&self.vault, &mut self.sync);
        orbist_trace::skip!("Preflight enrollment before granting custody keys");
        let name = challenge.target.clone();
        if vault.is_some() && sync.is_some() {
            next.enroll(&name, Grants::default())
                .map_err(|_| UNAUTHORIZED)?;
        }
        let recipient = next
            .approve_with("local", challenge, true, now, |request| {
                let (Some(vault), Some((_, keys, _))) = (vault, sync.as_mut()) else {
                    return Ok(None);
                };
                let recipient: Recipient = serde_json::from_str(&request.public_key)?;
                let granted = if request.role == WRITER {
                    keys.authorize_writer(recipient)
                } else {
                    keys.authorize(recipient)
                };
                granted.map_err(|_| anyhow::anyhow!(UNAUTHORIZED))?;
                if vault.save_custody(keys).is_err() {
                    keys.revoke(recipient).ok();
                    anyhow::bail!(UNAUTHORIZED);
                }
                Ok(Some(recipient))
            })
            .map_err(|_| UNAUTHORIZED)?;
        let (Some(recipient), Some(vault), Some((_, keys, _))) =
            (recipient, &self.vault, &self.sync)
        else {
            return Ok(());
        };
        let folder = vault.phones().join(&name);
        std::fs::create_dir_all(&folder).map_err(|_| UNAUTHORIZED)?;
        let key = keys.derive(&format!("outbox:{name}"));
        let outbox =
            Outbox::open(&folder, "personal-cloud", &name, &key).map_err(|_| UNAUTHORIZED)?;
        let mut members = self.members.clone();
        members.push(Member {
            id: device,
            name: name.clone(),
            recipient,
            revoked: false,
        });
        vault.save_members(&members).map_err(|_| UNAUTHORIZED)?;
        self.members = members;
        self.mobile_devices.insert(device, name);
        self.phones.insert(device, outbox);
        Ok(())
    }

    pub(super) fn mobile_change(
        &mut self,
        home: &mut Coordinator,
        view: &CloudView,
        request: &Request,
    ) -> Result<Reply> {
        orbist_trace::skip!("Applies a mobile change whose payload can hold device secrets");
        let (current, epoch) = self.mobile.as_ref().ok_or(UNAUTHORIZED)?;
        let (mut next, epoch) = (current.clone(), *epoch);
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
                let challenge = challenge.clone();
                let resource = if challenge.role == WRITER {
                    Resource::Computers
                } else {
                    Resource::Phones
                };
                let fresh = self.counted(view) && self.reserve(resource, approval.device, view)?;
                if let Err(refusal) = self.admit(&mut next, approval.device, &challenge) {
                    if fresh {
                        self.release(resource, approval.device, view.workspace);
                    }
                    return Err(refusal);
                }
            }
            Request::RevokeDevice(change) => {
                let id = *checked(view, change)?;
                let device = self.mobile_devices.get(&id).ok_or(UNAUTHORIZED)?.clone();
                if let (Some(vault), Some((_, keys, _)), Some(member)) = (
                    &self.vault,
                    self.sync.as_mut(),
                    self.members.iter().find(|m| m.id == id),
                ) {
                    keys.revoke(member.recipient).map_err(|_| UNAUTHORIZED)?;
                    vault.save_custody(keys).map_err(|_| UNAUTHORIZED)?;
                }
                next.revoke(&device);
                self.revoke_relay_device(view.workspace, id, epoch.max(1));
                self.challenges.retain(|_, (peer, _)| *peer != id);
                if let Some(vault) = &self.vault {
                    vault
                        .save_challenges(&self.challenges)
                        .map_err(|_| UNAUTHORIZED)?;
                }
                self.phones.remove(&id);
                self.mobile_devices.remove(&id);
                if let Some(member) = self.members.iter_mut().find(|m| m.id == id) {
                    member.revoked = true;
                }
                self.release(Resource::Phones, id, view.workspace);
                self.release(Resource::Computers, id, view.workspace);
                if let Some(vault) = &self.vault {
                    vault
                        .save_members(&self.members)
                        .map_err(|_| UNAUTHORIZED)?;
                }
            }
            Request::QueueMobile(change) => {
                let id = *checked(view, change)?;
                if !self.phones.contains_key(&id) {
                    return Err(UNAUTHORIZED);
                }
                let mut phones = self.phones.values_mut().collect::<Vec<_>>();
                next.replay(&mut phones, epoch, now, |updated| {
                    let write =
                        put(KEY.into(), view.revision, updated).map_err(anyhow::Error::msg)?;
                    home.commit_with(None, &[write])
                        .map_err(|_| anyhow::anyhow!(UNAUTHORIZED))
                })
                .map_err(|_| UNAUTHORIZED)?;
                if let Some(vault) = &self.vault {
                    vault.save_authority(&next).map_err(|_| UNAUTHORIZED)?;
                }
                self.mobile = Some((next, epoch));
                return Ok(Reply::Done);
            }
            _ => return Err(UNAUTHORIZED),
        }
        if let Some(vault) = &self.vault {
            vault.save_authority(&next).map_err(|_| UNAUTHORIZED)?;
        }
        home.commit_with(None, &[put(KEY.into(), view.revision, &next)?])
            .map_err(|_| UNAUTHORIZED)?;
        self.mobile = Some((next, epoch));
        Ok(Reply::Done)
    }
}
