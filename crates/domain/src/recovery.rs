pub const MAX_AUTO_RECOVERIES: u8 = 3;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RecoveryState {
    #[default]
    Interrupted,
    Stopped,
    WaitingOnUser,
    #[serde(other)]
    Settled,
}

#[must_use]
pub const fn may_auto_recover(state: RecoveryState, consecutive: u8) -> bool {
    orbist_trace::skip!(
        "may_auto_recover is a pure decision or conversion and the caller records the outcome"
    );
    matches!(state, RecoveryState::Interrupted) && consecutive < MAX_AUTO_RECOVERIES
}

pub struct CommittedTopology<'a> {
    pub data_voters: &'a [&'a str],
    pub witness: Option<&'a str>,
    pub leader: &'a str,
    pub epoch: u64,
}

pub enum PromotionAuthorization<'a> {
    PlannedHandoff,
    AuthorizedManualRecovery,
    VerifiedVotes(&'a [&'a str]),
}

pub struct PromotionEvidence<'a> {
    pub candidate: &'a str,
    pub epoch: u64,
    pub eligible: bool,
    pub data_current: bool,
    pub prior_leader_fenced: bool,
    pub authorization: PromotionAuthorization<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

impl std::fmt::Display for PromotionBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        orbist_trace::skip!("Formats the refusal already recorded by the takeover operation");
        f.write_str(match self {
            Self::InvalidTopology => "Check the home and standby setup before trying again.",
            Self::IneligibleCandidate => "This computer cannot take over. Choose a standby.",
            Self::StaleEpoch => "The home has changed. Refresh Devices and try again.",
            Self::StaleData => "Wait for this standby to catch up, then try again.",
            Self::PriorLeaderUnfenced => "The current home cannot be reached, so this computer cannot safely take over. Start the home again, then try Take over.",
            Self::HandoffOrManualRecoveryRequired => "Hand off from the home or confirm Take over on the standby.",
            Self::InvalidVotes => "Votes could not be verified. Reconnect the voters and try again.",
            Self::MajorityRequired => "Reconnect a majority of voters and try again.",
        })
    }
}

#[allow(clippy::missing_errors_doc)]
pub fn admit_promotion(
    topology: &CommittedTopology<'_>,
    evidence: &PromotionEvidence<'_>,
) -> Result<(), PromotionBlock> {
    use PromotionAuthorization::{AuthorizedManualRecovery, PlannedHandoff, VerifiedVotes};
    use PromotionBlock::{
        HandoffOrManualRecoveryRequired, IneligibleCandidate, InvalidTopology, InvalidVotes,
        MajorityRequired, PriorLeaderUnfenced, StaleData, StaleEpoch,
    };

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
    let restores_itself =
        candidate == topology.leader && !matches!(evidence.authorization, VerifiedVotes(_));
    if !evidence.eligible || restores_itself || !data.contains(&candidate) {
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

    let voter_count = data.len() + usize::from(witness.is_some());
    match (voter_count, &evidence.authorization) {
        (2, PlannedHandoff | AuthorizedManualRecovery) => Ok(()),
        (2, _) => Err(HandoffOrManualRecoveryRequired),
        (3, VerifiedVotes(verified_voter_ids)) => {
            if verified_voter_ids.iter().enumerate().any(|(i, id)| {
                verified_voter_ids[..i].contains(id) || !(data.contains(id) || witness == Some(*id))
            }) {
                return Err(InvalidVotes);
            }
            if witness.is_some()
                && !verified_voter_ids.contains(&candidate)
                && verified_voter_ids.len() >= 2
            {
                return Err(InvalidVotes);
            }
            if verified_voter_ids.len() < 2 {
                return Err(MajorityRequired);
            }
            Ok(())
        }
        _ => Err(MajorityRequired),
    }
}

#[derive(Clone, Copy)]
pub enum EffectOutcome {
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

#[must_use]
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

    #[test]
    fn only_interrupted_runs_below_the_limit_can_auto_recover() {
        use RecoveryState::*;
        for state in [Stopped, Settled, WaitingOnUser] {
            assert!(!may_auto_recover(state, 0));
            for count in 1..=u8::MAX {
                assert!(!may_auto_recover(state, count), "{state:?} at {count}");
            }
        }
        assert!(may_auto_recover(Interrupted, 0));
        assert!(may_auto_recover(Interrupted, 1));
        assert!(may_auto_recover(Interrupted, 2));
        assert!(!may_auto_recover(Interrupted, 3));
        assert!(!may_auto_recover(Interrupted, u8::MAX));
    }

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
        evidence.authorization = VerifiedVotes(&["a", "w"]);
        assert_eq!(admit(&topology, &evidence), Err(InvalidVotes));
        evidence.authorization = VerifiedVotes(&["b"]);
        assert_eq!(admit(&topology, &evidence), Err(MajorityRequired));
        evidence.authorization = VerifiedVotes(&["a", "b"]);
        assert_eq!(admit(&topology, &evidence), Ok(()));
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
