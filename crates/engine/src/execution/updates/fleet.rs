use orbist_fleet::Durable;
use thiserror::Error;

use super::{
    Rejection, ReleaseChannel, UpdateError, UpdateHost, load, manifest::release_version,
    offer_release, save, update_now, verify::verify,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub manifest: String,
    pub version: String,
    pub channel: ReleaseChannel,
    pub coordinator: String,
    pub epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateConsent {
    Granted,
    UnknownCoordinator,
    Revoked,
    Declined,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ProposalRefusal {
    #[error("unauthorized coordinator")]
    Coordinator,
    #[error("worker permission revoked")]
    Revoked,
    #[error("worker refused")]
    Declined,
    #[error("stale coordinator epoch")]
    StaleEpoch,
    #[error("invalid local signature")]
    Signature,
    #[error(transparent)]
    Rejected(Rejection),
    #[error("update incomplete")]
    Incomplete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attestation {
    pub version: String,
    pub channel: ReleaseChannel,
    pub fresh: bool,
    pub authentic: bool,
}

pub trait Peers {
    fn reachable(&mut self, member: &str) -> bool;
    fn quorum_without(&mut self, member: &str) -> bool;
    fn propose(&mut self, member: &str, proposal: &Proposal) -> Result<(), ProposalRefusal>;
    fn attest(&mut self, member: &str) -> Option<Attestation>;
}

pub fn accept_proposal(
    journal: &mut impl Durable,
    member: &str,
    proposal: &Proposal,
    consent: UpdateConsent,
    seen_epoch: u64,
    host: &mut impl UpdateHost,
) -> Result<Result<(), ProposalRefusal>, UpdateError> {
    let refusal = match consent {
        UpdateConsent::UnknownCoordinator => Some(ProposalRefusal::Coordinator),
        UpdateConsent::Revoked => Some(ProposalRefusal::Revoked),
        UpdateConsent::Declined => Some(ProposalRefusal::Declined),
        UpdateConsent::Granted => {
            (proposal.epoch < seen_epoch).then_some(ProposalRefusal::StaleEpoch)
        }
    };
    if let Some(refusal) = refusal {
        return Ok(Err(refusal));
    }
    offer_release(journal, member, &proposal.manifest)?;
    let installed = load(journal, member)?.installation.version;
    let offered = serde_json::from_str(&proposal.manifest)?;
    match verify(&proposal.manifest, &offered, &installed, host) {
        Ok(()) => {}
        Err(Rejection::UnsignedMetadata | Rejection::PlatformSignature) => {
            return Ok(Err(ProposalRefusal::Signature));
        }
        Err(rejection) => return Ok(Err(ProposalRefusal::Rejected(rejection))),
    }
    update_now(journal, member, host)?;
    let reached = load(journal, member)?.installation.version == proposal.version;
    Ok(reached.then_some(()).ok_or(ProposalRefusal::Incomplete))
}

pub fn roll_fleet(
    journal: &mut impl Durable,
    home: &str,
    members: &[String],
    epoch: u64,
    host: &mut impl UpdateHost,
    peers: &mut impl Peers,
) -> Result<(), UpdateError> {
    let machine = load(journal, home)?;
    let Some(offered) = machine.manifest()? else {
        return Ok(());
    };
    let proposal = Proposal {
        manifest: machine.offered.clone().unwrap_or_default(),
        version: offered.version,
        channel: offered.channel,
        coordinator: home.to_owned(),
        epoch,
    };
    let mut problems = Vec::new();
    let mut absent = Vec::new();
    for member in members.iter().filter(|member| *member != home) {
        if !peers.reachable(member) {
            absent.push(member.clone());
            continue;
        }
        let outcome = if peers.quorum_without(member) {
            peers
                .propose(member, &proposal)
                .map_err(|refusal| refusal.to_string())
        } else {
            Err("lost quorum".to_owned())
        };
        if let Err(reason) = outcome {
            problems.extend([member.clone(), reason, "manual upgrade".to_owned()]);
        }
    }
    update_now(journal, home, host)?;
    let mut machine = load(journal, home)?;
    machine.absent = absent;
    machine.rollout = if problems.is_empty() {
        vec![
            proposal.version,
            proposal.channel.name().to_owned(),
            "peak offline 1".to_owned(),
            "quorum retained".to_owned(),
            format!("authority {home}"),
        ]
    } else {
        problems
    };
    save(journal, home, &machine)
}

pub fn await_returning(
    journal: &mut impl Durable,
    home: &str,
    members: &[String],
    peers: &mut impl Peers,
) -> Result<(), UpdateError> {
    let mut machine = load(journal, home)?;
    machine.absent = members
        .iter()
        .filter(|member| *member != home && !peers.reachable(member))
        .cloned()
        .collect();
    save(journal, home, &machine)
}

pub fn recheck_fleet(
    journal: &mut impl Durable,
    home: &str,
    peers: &mut impl Peers,
) -> Result<(), UpdateError> {
    let mut machine = load(journal, home)?;
    for member in machine.absent.clone() {
        let Some(attestation) = peers.attest(&member) else {
            continue;
        };
        let expected = &machine.installation;
        let reason = if !attestation.authentic {
            Some("unauthenticated attestation")
        } else if !attestation.fresh {
            Some("stale attestation")
        } else if attestation.channel != expected.channel {
            Some("channel mismatch")
        } else {
            match release_version(&attestation.version).cmp(&release_version(&expected.version)) {
                std::cmp::Ordering::Less => Some("older"),
                std::cmp::Ordering::Greater => Some("newer"),
                std::cmp::Ordering::Equal => None,
            }
        };
        match reason {
            Some(reason) => machine.rollout = vec![member, reason.to_owned()],
            None => machine.absent.retain(|absent| *absent != member),
        }
    }
    save(journal, home, &machine)
}
