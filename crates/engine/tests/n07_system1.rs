#![allow(clippy::unwrap_used)]
mod system1;
use orbist_engine::execution::{Judge, provider::*};
use orbist_policy::Permission;
use orbist_routing::routes::{Mode, Route};
use orbist_system1::{Answer, Candidate, Failure, Tier};
use serde_json::json;
use system1::*;

#[test]
fn skip_missing_key() {
    let mut r = rig(Permission::Allow);
    r.keys.missing = true;
    let (answer, calls) = r.run(&choice(), vec![Ok(json!({"answer":{"choice":"b"}}))], false);
    assert_eq!(answer, Some(Answer::Choice("b".into())));
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0["model"], "second");
    assert_eq!(r.paid.len(), 1);
    r.keys.locked = true;
    assert_eq!(r.run(&choice(), vec![], false), (None, vec![]));
}

#[test]
fn bound_outage() {
    let mut r = rig(Permission::Allow);
    r.config.limits.deadline_ms = 25;
    let (answer, calls) = r.run(
        &choice(),
        vec![
            Err(Failure::Timeout),
            Err(Failure::Unavailable),
            Err(Failure::Unavailable),
        ],
        false,
    );
    assert_eq!(answer, None);
    assert_eq!(calls.iter().map(|c| c.1).collect::<Vec<_>>(), [25, 15, 5]);
    assert_eq!(r.paid.len(), 3);
    r.scope.operation = "next".into();
    r.config.limits.deadline_ms = 10;
    let (answer, calls) = r.run(
        &choice(),
        vec![Ok(json!({"answer":{"choice":"b"},"usage":{"input":4}}))],
        false,
    );
    assert_eq!((answer, calls.len()), (None, 1));
    assert_eq!(r.paid.last().unwrap().attempt.usage.input, Some(4));
}

struct Last;
impl Judge for Last {
    fn choose(&mut self, _: &str, choices: &[&str]) -> Option<String> {
        assert_eq!(choices, ["fast", "best"]);
        Some("best".into())
    }
}
#[test]
fn honor_routing_mode() {
    let mut r = rig(Permission::Allow);
    let candidates = [
        ("base", Tier::Low),
        ("fast", Tier::High),
        ("best", Tier::High),
    ]
    .map(|(id, tier)| Candidate {
        id: id.into(),
        tier,
        family: None,
    });
    let upstream = Route {
        model: "base",
        account: "fixed",
    };
    let best = Route {
        model: "best",
        ..upstream
    };
    let mut launch = |mode, pin, budget| {
        let plan = TierPlan {
            mode,
            upstream,
            pin,
            subject: "fix",
            complexity: Some(Tier::High),
            family: None,
            policy_revision: 1,
        };
        plan.route(&mut r.journal, &mut Last, &candidates, |route| {
            route.model != "best" || budget
        })
        .unwrap()
    };
    let preview = launch(Mode::Preview, None, true).unwrap();
    assert_eq!(preview.executes, upstream);
    assert_eq!(preview.comparison, Some(best));
    assert_eq!(
        launch(Mode::Upstream, None, true).unwrap().executes,
        upstream
    );
    assert_eq!(launch(Mode::Active, None, true).unwrap().executes, best);
    assert_eq!(
        launch(Mode::Active, Some("base"), true).unwrap().executes,
        upstream
    );
    assert_eq!(
        launch(Mode::Active, None, false).unwrap().executes.model,
        "fast"
    );
    assert!(launch(Mode::Active, Some("best"), false).is_none());
}

#[test]
fn invalidate_binding_cache() {
    use orbist_engine::execution::judge;
    use std::cell::Cell;
    let mut r = rig(Permission::Allow);
    let dir = tempfile::tempdir().unwrap();
    let mut cache = orbist_store::Store::open(&dir.path().join("cache")).unwrap();
    let clock = Cell::new(0);
    let mut wire = Wire {
        clock: &clock,
        home: &r.home,
        calls: vec![],
        responses: vec![Ok(json!({"answer":{"choice":"b"}})); 3],
        revoke: false,
    };
    for (i, (binding, project)) in [(1, 1), (1, 1), (2, 1), (2, 2)].into_iter().enumerate() {
        r.bindings[0].revision = binding;
        r.scope.project_revision = project;
        r.scope.operation = i.to_string();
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
            record: &mut |receipt| r.paid.push(receipt),
        };
        assert_eq!(
            judge(&mut cache, &mut chain, "fix", 1, &["a", "b"]).unwrap(),
            Some("b")
        );
    }
    assert_eq!(wire.calls.len(), 3);
    assert_eq!(r.paid.len(), 3);
}

#[test]
fn skip_unavailable_slot() {
    let mut r = rig(Permission::Allow);
    r.config.chain = vec![orbist_system1::Target::CheapestSlotted];
    r.bindings[0].target = orbist_system1::Target::CheapestSlotted;
    r.bindings[0].slot.estimated_micros = Some(1);
    r.keys.missing = true;
    let (answer, calls) = r.run(&choice(), vec![Ok(json!({"answer":{"choice":"a"}}))], false);
    assert_eq!(answer, Some(Answer::Choice("a".into())));
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0["model"], "last");
}

use orbist_engine::execution::spill::compact;
use orbist_system1::{Handle, Output, Page, SpillError, SpillStore};
struct Full;
impl SpillStore for Full {
    fn put(&mut self, _: &Output) -> Result<Handle, SpillError> {
        Err(SpillError::Storage)
    }
    fn read(&self, _: &Handle, _: u64, _: u32) -> Result<Page, SpillError> {
        Err(SpillError::Unavailable)
    }
    fn remove(&mut self, _: &Handle) -> Result<(), SpillError> {
        Err(SpillError::Storage)
    }
}
#[test]
fn keep_output_on_spill_failure() {
    let output = Output {
        stdout: b"repeat\n".repeat(300),
        stderr: vec![],
        exit: Some(0),
    };
    assert_eq!(compact(&mut Full, &output, 10, None), (output, None));
}

#[test]
fn reclaim_expired_spill_before_enforcing_quota() -> Result<(), Box<dyn std::error::Error>> {
    use orbist_engine::execution::spill::{Owner, Spills};
    let dir = tempfile::tempdir()?;
    let open = |now| {
        Spills::new(
            dir.path(),
            [5; 32],
            Owner {
                user: "u".into(),
                machine: "m".into(),
                project: "p".into(),
                session: "s".into(),
                operation: "o".into(),
                revision: 1,
            },
            now,
            now + 1,
            1800,
        )
    };
    let output = Output {
        stdout: vec![42; 1024],
        stderr: vec![],
        exit: None,
    };
    let handle = open(0).put(&output).ok();
    assert!(handle.is_some());
    assert!(open(1).put(&output).is_ok());
    assert!(!dir.path().join(handle.ok_or("missing")?.0).exists());
    Ok(())
}

#[test]
fn never_send_worker_ties_to_the_chain() {
    use orbist_engine::execution::{Launch, Machine, Station, route};
    use std::{
        cell::Cell,
        collections::{BTreeMap, BTreeSet},
    };
    let mut r = rig(Permission::Allow);
    let home = orbist_fleet::Coordinator::new(r.home.0.clone(), ([127, 0, 0, 1], 1).into());
    let station = |id| Station {
        machine: Machine {
            id,
            grants: BTreeSet::new(),
            signed_in: BTreeSet::new(),
            applied: BTreeMap::new(),
            unsupported: BTreeSet::new(),
        },
        peer: home.identity(),
        online: true,
    };
    let launch = Launch {
        task: "t",
        needs: &[],
        portable: &BTreeSet::new(),
        pinned: None,
        now: 0,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut db = orbist_store::Store::open(&dir.path().join("db")).unwrap();
    let mut wire = Wire {
        clock: &Cell::new(0),
        home: &r.home,
        calls: vec![],
        responses: vec![Ok(json!({"answer":{"choice":"right"}})); 3],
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
        record: &mut |_| {},
    };
    let picked = route(
        &mut db,
        &home,
        &launch,
        &[station("right"), station("left")],
        &mut chain,
    )
    .unwrap();
    assert_eq!(wire.calls, vec![]);
    assert_eq!(picked.machine, "left");
}

#[test]
fn model_page_returns_permitted_scrubbed_lines() -> Result<(), Box<dyn std::error::Error>> {
    use orbist_engine::execution::{
        Scrubber,
        spill::{Owner, Spills},
    };
    use orbist_system1::SpillStore;
    use secrecy::SecretString;
    let dir = tempfile::tempdir()?;
    let mut spills = Spills::new(
        dir.path(),
        [3; 32],
        Owner {
            user: "u".into(),
            machine: "m".into(),
            project: "p".into(),
            session: "s".into(),
            operation: "o".into(),
            revision: 1,
        },
        0,
        10,
        1 << 20,
    );
    let output = Output {
        stdout:
            b"ok: built\nnoise line\nerror: bad file src/a.rs:3 for canary\nwarning: token leaked\n"
                .to_vec(),
        stderr: b"fatal: stack overflow\nprivate detail\n".to_vec(),
        exit: Some(1),
    };
    let handle = spills.put(&output).map_err(|e| format!("{e:?}"))?;
    let scrubber = Scrubber::new([SecretString::from("canary")])?;
    let page = spills
        .model_page(&handle, 0, 4096, &scrubber)
        .map_err(|e| format!("{e:?}"))?;
    let text = String::from_utf8(page.bytes)?;
    assert_eq!(
        text,
        "stdout\nok: built\n[withheld]\nerror: bad file src/a.rs:3 for [masked]\n[withheld]\nstderr\nfatal: stack overflow\n[withheld]\n"
    );
    assert_eq!(page.next, None);
    let first = spills
        .model_page(&handle, 0, 10, &scrubber)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(first.next, Some(10));
    assert!(spills.model_page(&handle, 0, 0, &scrubber).is_err());
    Ok(())
}

#[test]
fn attempt_receipts_snapshot_the_binding_price() {
    use orbist_engine::execution::{System1Receipt, system1_receipts};
    let mut r = rig(Permission::Allow);
    r.run(
        &choice(),
        vec![Ok(
            json!({"answer":{"choice":"b"},"usage":{"input":4,"output":2}}),
        )],
        false,
    );
    assert_eq!(r.paid[0].price_per_million, Some(250_000));
    let receipts = system1_receipts(&r.journal).unwrap();
    assert_eq!(receipts.len(), 1);
    assert!(matches!(
        receipts[0].1,
        System1Receipt::Attempt {
            price_per_million: Some(250_000),
            ..
        }
    ));
}

struct Picks(&'static str, bool);
impl Judge for Picks {
    fn tiers_enabled(&self) -> bool {
        self.1
    }
    fn choose(&mut self, _: &str, choices: &[&str]) -> Option<String> {
        assert_eq!(choices, ["cheap-a", "cheap-b"]);
        Some(self.0.into())
    }
}

#[test]
fn route_decisions_use_the_tier_plan() {
    use orbist_engine::execution::{
        RouteJob, RouteOption, add_route_option, decide_route, decide_route_with,
        keep_route_candidates, keep_route_job,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut db = orbist_store::Store::open(&dir.path().join("db")).unwrap();
    add_route_option(
        &mut db,
        RouteOption {
            local: false,
            account: "work".into(),
            model: "premium".into(),
        },
    )
    .unwrap();
    let candidate = |id: &str, tier| Candidate {
        id: id.into(),
        tier,
        family: None,
    };
    keep_route_candidates(
        &mut db,
        "work",
        &[
            candidate("premium", Tier::High),
            candidate("cheap-a", Tier::Low),
            candidate("cheap-b", Tier::Low),
        ],
    )
    .unwrap();
    let job = |mode: &str| RouteJob {
        mode: mode.into(),
        level: "low".into(),
        stage: "build".into(),
        budget: None,
        estimate: 0,
    };
    keep_route_job(&mut db, "task", &job("Active")).unwrap();
    let active = decide_route_with(&mut db, "task", &mut Picks("cheap-b", true))
        .unwrap()
        .unwrap();
    assert_eq!(
        (active.account.as_str(), active.model.as_str()),
        ("work", "cheap-b")
    );
    keep_route_job(&mut db, "task", &job("Preview")).unwrap();
    let preview = decide_route_with(&mut db, "task", &mut Picks("cheap-a", true))
        .unwrap()
        .unwrap();
    assert_eq!(preview.model, "premium");
    assert_eq!(preview.comparison, Some(("work".into(), "cheap-b".into())));
    let baseline = decide_route(&db, "task").unwrap();
    let off = decide_route_with(&mut db, "task", &mut Picks("cheap-a", false)).unwrap();
    assert_eq!(off, baseline);
}

#[test]
fn sweep_removes_only_expired_spills_without_a_read() -> Result<(), Box<dyn std::error::Error>> {
    use orbist_engine::execution::spill::{Owner, Spills, sweep};
    let dir = tempfile::tempdir()?;
    let owner = Owner {
        user: "u".into(),
        machine: "m".into(),
        project: "p".into(),
        session: "s".into(),
        operation: "o".into(),
        revision: 1,
    };
    let output = Output {
        stdout: b"data".to_vec(),
        stderr: vec![],
        exit: None,
    };
    let mut short = Spills::new(dir.path(), [4; 32], owner.clone(), 0, 10, 1 << 20);
    let mut long = Spills::new(dir.path(), [4; 32], owner, 0, 100, 1 << 20);
    let old = short.put(&output).map_err(|e| format!("{e:?}"))?;
    let fresh = long.put(&output).map_err(|e| format!("{e:?}"))?;
    std::fs::write(dir.path().join("unrelated.txt"), b"keep")?;
    assert_eq!(sweep(dir.path(), &[4; 32], 5, 1 << 20), 0);
    assert_eq!(sweep(dir.path(), &[9; 32], 50, 1 << 20), 0);
    assert!(dir.path().join(&old.0).exists());
    assert_eq!(sweep(dir.path(), &[4; 32], 50, 1 << 20), 1);
    assert!(!dir.path().join(&old.0).exists());
    assert!(dir.path().join(&fresh.0).exists());
    assert!(dir.path().join("unrelated.txt").exists());
    Ok(())
}
