#[path = "support/rank.rs"]
mod rank;
#[allow(clippy::unwrap_used)]
#[path = "../../engine/tests/system1/mod.rs"]
mod system1;
use orbist_engine::execution::{
    Launch, Machine, Station, judge,
    provider::Chain,
    route,
    spill::{self, Owner, Spills},
    system1_totals,
};
use orbist_policy::Permission;
use orbist_protocol::Role;
use orbist_routing::{accounts::*, rank};
use orbist_store::Store;
use orbist_system1::{Output, SpillStore};
use serde_json::json;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use system1::*;

mod support;
fn account(id: &str, headroom: u32) -> AccountState<'_> {
    AccountState {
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
    }
}

#[tokio::test(start_paused = true)]
async fn rank_without_tokens() -> anyhow::Result<()> {
    let mut r = rig(Permission::Allow);
    let dir = tempfile::tempdir()?;
    let mut journal = Store::open(&dir.path().join("routing"))?;
    let mut fleet = support::fleet(&[("a", Role::Worker), ("b", Role::Worker)]).await?;
    let peers = [fleet.peer("a")?.clone(), fleet.peer("b")?.clone()];
    let stations = peers.each_ref().map(|peer| Station {
        machine: Machine {
            id: &peer.device_name,
            grants: BTreeSet::new(),
            signed_in: BTreeSet::new(),
            applied: BTreeMap::new(),
            unsupported: BTreeSet::new(),
        },
        peer,
        online: true,
    });
    let launch = Launch {
        task: "rank",
        needs: &[],
        pinned: None,
        portable: &BTreeSet::new(),
        now: 1,
    };
    let clock = Cell::new(0);
    let mut wire = Wire {
        clock: &clock,
        home: &r.home,
        calls: vec![],
        responses: vec![],
        revoke: false,
    };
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
        remaining_ms: &|| 1500,
        record: &mut |paid| r.paid.push(paid),
    };
    for _ in 0..2 {
        let picked = route(
            &mut journal,
            fleet.coordinator(),
            &launch,
            &stations,
            &mut chain,
        )?;
        assert_eq!(picked.machine, "a");
    }
    assert_eq!(wire.calls.len(), 0);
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

    assert_eq!(r.paid.len(), 0);
    assert_eq!(system1_totals(&r.journal, 0..100, None)?.tokens, Some(0));
    Ok(())
}

#[test]
fn outage_reaches_next_provider() {
    let mut r = rig(Permission::Allow);
    let (answer, calls) = r.run(
        &choice(),
        vec![
            Err(orbist_system1::Failure::Unavailable),
            Ok(json!({"answer":{"choice":"b"}})),
        ],
        false,
    );
    assert_eq!(answer, Some(orbist_system1::Answer::Choice("b".into())));
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].1 - calls[1].1, 10);
    assert_eq!(r.paid.len(), 2);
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
        responses: [
            vec![Err(orbist_system1::Failure::Unavailable); 3],
            vec![Ok(json!({"answer":{"choice":"b"}})); 4],
        ]
        .concat(),
        revoke: false,
    };
    for (index, (task, policy, tie, expected)) in [
        ("fix", 1, &["a", "b"][..], 0),
        ("fix", 1, &["a", "b"], 1),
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
        assert_eq!(
            judge(&mut cache, &mut chain, task, policy, tie)?,
            Some(if index == 0 { "a" } else { "b" })
        );
        assert_eq!(wire.calls.len(), 3 + expected);
        assert_eq!(r.paid.len(), 3 + expected);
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
