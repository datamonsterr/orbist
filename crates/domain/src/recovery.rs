//! Admission policy over supplied evidence. Callers handle consensus and fencing.
//! Verify evidence and commit authority changes against the same committed topology and epoch.

pub struct CommittedTopology<'a> {
    pub data_voters: &'a [&'a str],
    pub witness: Option<&'a str>,
    pub leader: &'a str,
    pub epoch: u64,
}

pub enum PromotionAuthorization<'a> {
    /// Approved by the current leader for this candidate and proposed epoch.
    PlannedHandoff,
    /// Authenticated and confirmed by an authorized operator for this promotion.
    AuthorizedManualRecovery,
    /// Voter identities verified for this topology, candidate, and proposed epoch.
    VerifiedVotes(&'a [&'a str]),
}

pub struct PromotionEvidence<'a> {
    pub candidate: &'a str,
    pub epoch: u64,
    pub eligible: bool,
    /// Current through acknowledged task state, requests, approvals, and their consumption.
    pub data_current: bool,
    /// Confirmed fence against the committed leader and its epoch.
    pub prior_leader_fenced: bool,
    pub authorization: PromotionAuthorization<'a>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PromotionBlock {
    InvalidTopology,
    IneligibleCandidate,
    StaleEpoch,
    StaleData,
    PriorLeaderUnfenced,
    HandoffOrManualRecoveryRequired,
    InvalidVotes,
    MajorityRequired,
}

pub fn admit_promotion(
    topology: &CommittedTopology<'_>,
    evidence: &PromotionEvidence<'_>,
) -> Result<(), PromotionBlock> {
    use PromotionBlock::*;

    let data = topology.data_voters;
    let witness = topology.witness;
    if !matches!((data.len(), witness), (1..=3, None) | (2, Some(_)))
        || witness == Some("")
        || !data.contains(&topology.leader)
    {
        return Err(InvalidTopology);
    }
    for (i, id) in data.iter().enumerate() {
        if id.is_empty() || data[..i].contains(id) || witness == Some(*id) {
            return Err(InvalidTopology);
        }
    }
    let candidate = evidence.candidate;
    if !evidence.eligible || candidate == topology.leader || !data.contains(&candidate) {
        return Err(IneligibleCandidate);
    }
    if evidence.epoch <= topology.epoch {
        return Err(StaleEpoch);
    }
    if !evidence.data_current {
        return Err(StaleData);
    }
    if !evidence.prior_leader_fenced {
        return Err(PriorLeaderUnfenced);
    }

    use PromotionAuthorization::*;
    let voter_count = data.len() + usize::from(witness.is_some());
    match (voter_count, &evidence.authorization) {
        (2, PlannedHandoff | AuthorizedManualRecovery) => Ok(()),
        (2, _) => Err(HandoffOrManualRecoveryRequired),
        (3, VerifiedVotes(votes)) => {
            if votes.iter().enumerate().any(|(i, id)| {
                votes[..i].contains(id) || !(data.contains(id) || witness == Some(*id))
            }) {
                return Err(InvalidVotes);
            }
            if votes.len() < 2 {
                return Err(MajorityRequired);
            }
            Ok(())
        }
        _ => Err(MajorityRequired),
    }
}

pub enum EffectOutcome {
    /// Reconciliation verified that the effect did not occur.
    ConfirmedNotApplied,
    Uncertain,
    ConfirmedSuccess,
}

#[derive(Debug, PartialEq, Eq)]
pub enum EffectDecision {
    MayAttempt,
    HoldForReconciliation,
    PreserveSuccess,
}

/// Decide from the recovered outcome of a durable intent.
pub fn recover_effect(outcome: EffectOutcome) -> EffectDecision {
    match outcome {
        EffectOutcome::ConfirmedNotApplied => EffectDecision::MayAttempt,
        EffectOutcome::Uncertain => EffectDecision::HoldForReconciliation,
        EffectOutcome::ConfirmedSuccess => EffectDecision::PreserveSuccess,
    }
}

#[cfg(test)]
mod tests {
    use super::{PromotionAuthorization::*, PromotionBlock::*, admit_promotion as admit, *};

    const TWO: CommittedTopology<'_> = CommittedTopology {
        data_voters: &["a", "b"],
        witness: None,
        leader: "a",
        epoch: 7,
    };
    const THREE: CommittedTopology<'_> = CommittedTopology {
        data_voters: &["a", "b", "c"],
        ..TWO
    };
    const HANDOFF: PromotionEvidence<'_> = PromotionEvidence {
        candidate: "b",
        epoch: 8,
        eligible: true,
        data_current: true,
        prior_leader_fenced: true,
        authorization: PlannedHandoff,
    };

    #[test]
    fn partitions_need_a_majority_of_the_committed_topology() {
        let mut evidence = HANDOFF;
        assert_eq!(admit(&THREE, &evidence), Err(MajorityRequired));
        evidence.authorization = VerifiedVotes(&["b"]);
        assert_eq!(admit(&THREE, &evidence), Err(MajorityRequired));
        evidence.authorization = VerifiedVotes(&["b", "c"]);
        assert_eq!(admit(&THREE, &evidence), Ok(()));
        evidence.prior_leader_fenced = false;
        assert_eq!(admit(&THREE, &evidence), Err(PriorLeaderUnfenced));
    }

    #[test]
    fn duplicate_and_unknown_votes_cannot_form_a_majority() {
        for votes in [["b", "b"], ["b", "unknown"]] {
            let mut evidence = HANDOFF;
            evidence.authorization = VerifiedVotes(&votes);
            assert_eq!(admit(&THREE, &evidence), Err(InvalidVotes));
        }
        let topology = CommittedTopology {
            witness: Some("b"),
            ..TWO
        };
        assert_eq!(admit(&topology, &HANDOFF), Err(InvalidTopology));
    }

    #[test]
    fn two_data_voters_require_handoff_or_authorized_manual_recovery() {
        let mut evidence = HANDOFF;
        assert_eq!(admit(&TWO, &evidence), Ok(()));
        evidence.authorization = AuthorizedManualRecovery;
        assert_eq!(admit(&TWO, &evidence), Ok(()));
        evidence.data_current = false;
        assert_eq!(admit(&TWO, &evidence), Err(StaleData));
        evidence.data_current = true;
        evidence.prior_leader_fenced = false;
        assert_eq!(admit(&TWO, &evidence), Err(PriorLeaderUnfenced));
        evidence.prior_leader_fenced = true;
        evidence.authorization = VerifiedVotes(&["a", "b"]);
        assert_eq!(admit(&TWO, &evidence), Err(HandoffOrManualRecoveryRequired));
    }

    #[test]
    fn stale_authority_and_ineligible_candidates_block_promotion() {
        let mut evidence = HANDOFF;
        for epoch in [6, 7] {
            evidence.epoch = epoch;
            assert_eq!(admit(&TWO, &evidence), Err(StaleEpoch));
        }
        evidence.epoch = 8;
        evidence.eligible = false;
        assert_eq!(admit(&TWO, &evidence), Err(IneligibleCandidate));
    }

    #[test]
    fn witness_can_vote_but_cannot_lead_or_replace_data() {
        let topology = CommittedTopology {
            witness: Some("w"),
            ..TWO
        };
        let mut evidence = HANDOFF;
        evidence.authorization = VerifiedVotes(&["b", "w"]);
        assert_eq!(admit(&topology, &evidence), Ok(()));
        evidence.data_current = false;
        assert_eq!(admit(&topology, &evidence), Err(StaleData));
        evidence.data_current = true;
        evidence.candidate = "w";
        assert_eq!(admit(&topology, &evidence), Err(IneligibleCandidate));
    }

    #[test]
    fn effect_recovery_holds_uncertain_outcomes_and_preserves_success() {
        use EffectDecision::*;
        use EffectOutcome::*;
        assert_eq!(recover_effect(ConfirmedNotApplied), MayAttempt);
        assert_eq!(recover_effect(Uncertain), HoldForReconciliation);
        assert_eq!(recover_effect(ConfirmedSuccess), PreserveSuccess);
    }
}
