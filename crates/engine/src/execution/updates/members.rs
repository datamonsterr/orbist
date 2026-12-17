use std::{
    thread,
    time::{Duration, Instant},
};

use orbist_fleet::{Caller, Durable, Follower, Reply, Request};
use serde::{Deserialize, Serialize};

use super::{
    Attestation, Census, Peers, Proposal, ProposalRefusal, UpdateConsent, UpdateHost,
    accept_proposal, load, release_version,
};

const RETURN_POLL: Duration = Duration::from_millis(200);
const RETURN_PATIENCE: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemberStanding {
    pub opted_in: bool,
    pub restarting: bool,
}

#[derive(Serialize, Deserialize)]
enum Ask {
    Propose(Proposal),
    Attest,
}

#[derive(Serialize, Deserialize)]
enum Answer {
    Proposed(Result<(), ProposalRefusal>),
    Attested(Attestation),
}

#[must_use]
pub fn is_proposal(body: &str) -> bool {
    matches!(serde_json::from_str(body), Ok(Ask::Propose(_)))
}

pub fn answer_member(
    journal: &mut impl Durable,
    member: &str,
    caller: &Caller,
    standing: MemberStanding,
    host: &mut impl UpdateHost,
    body: &str,
) -> Option<String> {
    let answer = match serde_json::from_str(body).ok()? {
        Ask::Propose(proposal) => {
            let consent = if caller.from != caller.leader || proposal.coordinator != caller.from {
                UpdateConsent::UnknownCoordinator
            } else if standing.opted_in {
                UpdateConsent::Granted
            } else {
                UpdateConsent::Declined
            };
            let seen = caller.generation;
            Answer::Proposed(
                accept_proposal(journal, member, &proposal, consent, seen, host)
                    .unwrap_or(Err(ProposalRefusal::Incomplete)),
            )
        }
        Ask::Attest => {
            let state = load(journal, member).ok()?;
            let fresh = state.admits() && !standing.restarting;
            let installation = state.installation;
            Answer::Attested(Attestation {
                version: installation.version,
                channel: installation.channel,
                fresh,
                authentic: true,
            })
        }
    };
    serde_json::to_string(&answer).ok()
}

pub struct FleetPeers<F> {
    home: String,
    voters: Vec<String>,
    members: Vec<F>,
}

impl<F: Follower> FleetPeers<F> {
    #[must_use]
    pub fn new(home: &str, voters: Vec<String>, members: Vec<F>) -> Self {
        Self {
            home: home.to_owned(),
            voters,
            members,
        }
    }

    fn member(&self, name: &str) -> Option<&F> {
        self.members.iter().find(|member| member.id() == name)
    }

    fn answers(&self, name: &str) -> bool {
        self.member(name)
            .is_some_and(|member| member.call(Request::Status).is_some())
    }

    fn returned(&mut self, name: &str, version: &str) -> bool {
        orbist_trace::skip!("Poll fresh version attestations until the peer restarts");
        let Some(expected) = release_version(version) else {
            return false;
        };
        let deadline = Instant::now() + RETURN_PATIENCE;
        while Instant::now() < deadline {
            let back = self.attest(name).is_some_and(|seen| {
                seen.fresh && release_version(&seen.version).as_ref() == Some(&expected)
            });
            if back {
                return true;
            }
            thread::sleep(RETURN_POLL);
        }
        false
    }

    fn ask(&self, name: &str, ask: &Ask) -> Option<Answer> {
        let body = serde_json::to_string(ask).ok()?;
        match self.member(name)?.call(Request::Member(body))? {
            Reply::Member(Some(answer)) => serde_json::from_str(&answer).ok(),
            _ => None,
        }
    }
}

impl<F: Follower> Peers for FleetPeers<F> {
    fn reachable(&mut self, member: &str) -> bool {
        self.answers(member)
    }

    fn quorum_without(&mut self, member: &str) -> bool {
        let staying = self
            .voters
            .iter()
            .filter(|voter| voter.as_str() != member)
            .filter(|voter| **voter == self.home || self.answers(voter))
            .count();
        staying * 2 > self.voters.len()
    }

    fn census(&mut self, restarting: &str) -> Census {
        let silent = self
            .members
            .iter()
            .map(Follower::id)
            .filter(|name| *name != restarting && !self.answers(name))
            .count();
        Census {
            offline: 1 + silent,
            quorum: self.quorum_without(restarting),
        }
    }

    fn propose(&mut self, member: &str, proposal: &Proposal) -> Result<Census, ProposalRefusal> {
        let census = self.census(member);
        if let Some(Answer::Proposed(outcome)) = self.ask(member, &Ask::Propose(proposal.clone())) {
            outcome?;
        }
        if self.returned(member, &proposal.version) {
            Ok(census)
        } else {
            Err(ProposalRefusal::Incomplete)
        }
    }

    fn attest(&mut self, member: &str) -> Option<Attestation> {
        match self.ask(member, &Ask::Attest)? {
            Answer::Attested(attestation) => Some(attestation),
            Answer::Proposed(_) => None,
        }
    }
}
