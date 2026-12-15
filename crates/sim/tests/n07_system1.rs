#[path = "support/rank.rs"]
mod rank;
#[allow(clippy::unwrap_used)]
#[path = "../../engine/tests/system1/mod.rs"]
mod system1;
use orbist_engine::execution::{
    judge,
    provider::Chain,
    spill::{self, Owner, Spills},
    system1_totals,
};
use orbist_policy::Permission;
use orbist_routing::{accounts::*, rank};
use orbist_store::Store;
use orbist_system1::{Output, SpillStore};
use serde_json::json;
use std::cell::Cell;
use system1::*;

#[test]
fn rank_without_tokens() -> anyhow::Result<()> {
    let mut r = rig(Permission::Allow);
    let account = |id, headroom| AccountState {
        id,
        headroom,
        active: 0,
        cap: 1,
        reserved_for_interactive: false,
        barrier: None,
        burn: 0,
        resets_in: 10,
        local_holder: true,
        warm: true,
        priority: 0,
        last_used: 0,
    };
    let request = AccountRequest {
        interactive: true,
        demand: 1,
    };
    for blocked in [false, true, false] {
        let mut a = rank::worker();
        a.admission.battery_blocked = blocked;
        let workers = [("b", rank::worker()), ("a", a)].into();
        let accounts = [
            account("second", 5),
            account("first", if blocked { 0 } else { 10 }),
        ];
        for _ in 0..2 {
            assert_eq!(
                rank(&rank::task(), &workers).ok(),
                Some(if blocked { vec!["b"] } else { vec!["a", "b"] })
            );
            assert_eq!(
                rank_accounts(&accounts, request, Choice::Auto),
                if blocked {
                    vec!["second"]
                } else {
                    vec!["first", "second"]
                }
            );
        }
    }
    r.home.1.set(true);
    let (answer, calls) = r.run(&choice(), vec![], false);
    assert!(answer.is_none() && calls.is_empty());
    assert!(r.paid.is_empty());
    assert_eq!(system1_totals(&r.journal, 0..100, None)?.tokens, Some(0));
    Ok(())
}

#[test]
fn reuse_only_current_judgment() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut r = rig(Permission::Allow);
    let clock = Cell::new(0);
    let mut wire = Wire {
        clock: &clock,
        home: &r.home,
        calls: vec![],
        responses: vec![Ok(json!({"answer":{"choice":"b"}})); 4],
        revoke: false,
    };
    for (index, (task, policy, tie, expected)) in [
        ("fix", 1, &["a", "b"][..], 1),
        ("fix", 1, &["a", "b"], 1),
        ("docs", 1, &["a", "b"], 2),
        ("fix", 2, &["a", "b"], 3),
        ("fix", 1, &["c", "b"], 4),
        ("fix", 1, &["b"], 4),
    ]
    .into_iter()
    .enumerate()
    {
        let mut cache = Store::open(&dir.path().join("home"))?;
        r.scope.operation = index.to_string();
        let mut chain = Chain {
            journal: &mut r.journal,
            home: &r.home,
            context: &r.scope,
            config: &r.config,
            bindings: &r.bindings,
            authorize: &|_, _| Ok(()),
            vault: &r.keys,
            scrubber: &r.scrubber,
            transport: &mut wire,
            remaining_ms: &|| 1500 - clock.get(),
            record: &mut |paid| r.paid.push(paid),
        };
        assert_eq!(judge(&mut cache, &mut chain, task, policy, tie)?, Some("b"));
        assert_eq!(wire.calls.len(), expected);
        assert_eq!(r.paid.len(), expected);
    }
    Ok(())
}

#[test]
fn requery_after_compaction() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let other = tempfile::tempdir()?;
    let owner = Owner {
        user: "me".into(),
        machine: "worker".into(),
        project: "app".into(),
        session: "s".into(),
        operation: "op".into(),
        revision: 1,
    };
    let open = |now| Spills::new(dir.path(), [1; 32], owner.clone(), now, 100, 1 << 20);
    let original = Output {
        stdout: format!(
            "{}private middle\n{}",
            "line\nother\n".repeat(300),
            "tail\n".repeat(600)
        )
        .into_bytes(),
        stderr: b"error: failed".to_vec(),
        exit: Some(1),
    };
    let (short, handle) = spill::compact(&mut open(1), &original, 128, None);
    let handle = handle.ok_or_else(|| anyhow::anyhow!("no handle"))?;
    assert!(!String::from_utf8_lossy(&short.stdout).contains("private middle"));
    assert!(String::from_utf8_lossy(&short.stdout).contains(&handle.0));
    let peer = Spills::new(other.path(), [2; 32], owner.clone(), 2, 100, 1 << 20);
    assert!(peer.read(&handle, 0, 64).is_err());
    assert_eq!(other.path().read_dir()?.count(), 0);
    let worker = open(2);
    let mut bytes = Vec::new();
    let mut offset = 0;
    loop {
        let page = worker
            .read(&handle, offset, 127)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        bytes.extend(page.bytes);
        let Some(next) = page.next else { break };
        assert!(next > offset && next <= spill::frame(&original).len() as u64);
        offset = next;
    }
    assert_eq!(bytes, spill::frame(&original));
    Ok(())
}
