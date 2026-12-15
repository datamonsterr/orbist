#![allow(clippy::unwrap_used)]
use orbist_engine::execution::spill::{Owner, Spills, compact, frame};
use orbist_system1::{Output, SpillError, SpillStore};
#[test]
fn confine_spill_reads() {
    let dir = tempfile::tempdir().unwrap();
    let owner = Owner {
        user: "owner".into(),
        machine: "desk".into(),
        project: "1".into(),
        session: "s".into(),
        operation: "op".into(),
        revision: 1,
    };
    let open = |owner, now| Spills::new(dir.path(), [7; 32], owner, now, 10, 100_000);
    let mut local = open(owner.clone(), 1);
    let output = Output {
        stdout: b"abc\n".repeat(400),
        stderr: b"late failure".to_vec(),
        exit: Some(2),
    };
    let (_, h) = compact(&mut local, &output, 40, None);
    let h = h.unwrap();
    for foreign in [
        Owner {
            project: "2".into(),
            ..owner.clone()
        },
        Owner {
            machine: "other".into(),
            ..owner.clone()
        },
        Owner {
            session: "other".into(),
            ..owner.clone()
        },
        Owner {
            revision: 2,
            ..owner.clone()
        },
    ] {
        assert_eq!(
            open(foreign, 2).read(&h, 0, 50),
            Err(SpillError::Unavailable)
        );
    }
    let restarted = open(owner.clone(), 3);
    assert_eq!(restarted.read(&h, u64::MAX, 1), Err(SpillError::Range));
    assert_eq!(restarted.read(&h, 0, u32::MAX), Err(SpillError::Range));
    let mut raw = vec![];
    loop {
        let page = restarted.read(&h, raw.len() as u64, 73).unwrap();
        raw.extend(page.bytes);
        if page.next.is_none() {
            break;
        }
    }
    assert_eq!(raw, frame(&output));
    assert_eq!(open(owner, 11).read(&h, 0, 1), Err(SpillError::Unavailable));
    assert_eq!(local.read(&h, 0, 1), Err(SpillError::Unavailable));
}
