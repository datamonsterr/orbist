#![allow(clippy::unwrap_used, clippy::panic)]

use orbist_domain::recovery::{
    CommittedTopology, PromotionAuthorization, PromotionBlock, PromotionEvidence, admit_promotion,
};

#[test]
fn forbid_witness_leadership() {
    let topology = CommittedTopology {
        data_voters: &["a", "b"],
        witness: Some("w"),
        leader: "a",
        epoch: 1,
    };
    assert_eq!(
        admit_promotion(&topology, &evidence("w", &["b", "w"])),
        Err(PromotionBlock::IneligibleCandidate)
    );
    let with_workers: [&[&str]; 2] = [
        &["b", "worker-0"],
        &["b", "worker-0", "worker-1", "worker-2", "worker-3"],
    ];
    for votes in with_workers {
        assert_eq!(
            admit_promotion(&topology, &evidence("b", votes)),
            Err(PromotionBlock::InvalidVotes)
        );
    }
    assert_eq!(
        admit_promotion(&topology, &evidence("b", &["b"])),
        Err(PromotionBlock::MajorityRequired)
    );
}

fn evidence<'a>(candidate: &'a str, votes: &'a [&'a str]) -> PromotionEvidence<'a> {
    PromotionEvidence {
        candidate,
        epoch: 2,
        eligible: true,
        data_current: true,
        prior_leader_fenced: true,
        authorization: PromotionAuthorization::VerifiedVotes(votes),
    }
}
