#![allow(clippy::unwrap_used)]
use orbist_engine::health::*;
use orbist_protocol::NodeKey;
use orbist_routing::Pressure;
use orbist_store::Store;
use std::collections::BTreeMap;

#[derive(Default)]
struct Cache(BTreeMap<u64, CacheEntry>, Vec<u64>);
impl CacheStore for Cache {
    fn with_exclusive(&mut self, id: u64, allow: fn(&CacheEntry) -> bool) -> Result<u64, Skip> {
        let entry = self.0.get(&id).ok_or(Skip::Missing)?;
        if id == 2 {
            return Err(Skip::Leased);
        }
        if !allow(entry) {
            return Err(Skip::Unsafe);
        }
        if id == 6 {
            return Err(Skip::Failed);
        }
        self.1.push(id);
        Ok(self.0.remove(&id).unwrap().bytes)
    }
}
#[test]
fn reclaim_unused() {
    let safe = CacheEntry {
        owned: true,
        contained: true,
        link: false,
        building: false,
        rebuildable: true,
        bytes: 20,
    };
    let mut cache = Cache(
        BTreeMap::from([
            (1, safe),
            (2, safe),
            (3, CacheEntry { link: true, ..safe }),
            (
                4,
                CacheEntry {
                    building: true,
                    ..safe
                },
            ),
            (
                5,
                CacheEntry {
                    owned: false,
                    ..safe
                },
            ),
            (6, safe),
            (
                7,
                CacheEntry {
                    contained: false,
                    ..safe
                },
            ),
            (
                8,
                CacheEntry {
                    rebuildable: false,
                    ..safe
                },
            ),
            (9, safe),
        ]),
        vec![],
    );
    let result = reclaim(&mut cache, 1..=9);
    assert_eq!(cache.1, [1, 9]);
    assert_eq!(result.bytes, 40);
    assert_eq!(result.skipped.len(), 7);
    assert_eq!(result.skipped[&2], Skip::Leased);
    assert_eq!(result.skipped[&6], Skip::Failed);
}

fn sample(boot: u64, sequence: u64) -> Sample {
    Sample {
        boot,
        sequence,
        observed: 1,
        revision: 3,
        session: Some(42),
        pressure: Pressure {
            free_mib: 4096,
            agent_limit: 2,
            build_limit: 1,
            agents: 0,
            builds: 0,
            battery_percent: Some(80),
            min_battery: 20,
            celsius: 50,
            max_celsius: 80,
        },
    }
}

#[test]
fn maintenance_history() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("db");
    let mut db = Store::open(&path).unwrap();
    let laptop = NodeKey("laptop".into());
    let desktop = NodeKey("desktop".into());
    let grants = [laptop.clone()];
    let host = Device::authorized(&laptop, &grants).unwrap();
    assert!(Device::authorized(&desktop, &grants).is_none());
    host.receive(&mut db, sample(1, 1), 4).unwrap();
    host.disconnect(&mut db).unwrap();
    let view = host.history(&db, 5).unwrap();
    assert!(view.stale);
    assert_eq!(view.samples.len(), 1);
    assert_eq!(view.samples[0].received, 4);
    assert!(!host.receive(&mut db, sample(1, 1), 7).unwrap());
    assert!(host.receive(&mut db, sample(2, 1), 8).unwrap());
    assert!(!host.receive(&mut db, sample(1, 99), 9).unwrap());
    assert_eq!(host.history(&db, 9).unwrap().last_contact(), Some(8));
    let attempt = |id| Attempt {
        id,
        action: Action::Update,
        session: Some(42),
    };
    let run = |db: &mut Store, id, success| {
        host.maintain(
            db,
            attempt(id),
            9,
            || Activity::Idle,
            || Outcome::Updated(success),
        )
        .unwrap()
    };
    assert_eq!(run(&mut db, 1, false), Outcome::Updated(false));
    drop(db);
    let mut db = Store::open(&path).unwrap();
    assert_eq!(run(&mut db, 1, true), Outcome::Updated(false));
    assert_eq!(run(&mut db, 2, true), Outcome::Updated(true));
    assert_eq!(host.history(&db, 10).unwrap().outcomes.len(), 2);
    assert!(host.history(&db, 1000).unwrap().stale);
    for seq in 2..=100 {
        host.receive(&mut db, sample(2, seq), 10 + seq).unwrap();
    }
    let view = host.history(&db, 111).unwrap();
    assert_eq!(view.samples.len(), HISTORY_LIMIT);
    assert_eq!(view.samples.last().unwrap().sample.sequence, 100);
    assert!(
        Device::authorized(&desktop, std::slice::from_ref(&desktop))
            .unwrap()
            .history(&db, 111)
            .unwrap()
            .samples
            .is_empty()
    );
}

#[test]
fn legacy_power_policy_and_pending_commands_are_retired() {
    use orbist_store::{Change, Scope};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("db");
    let node = NodeKey("worker".into());
    let host = Device::authorized(&node, std::slice::from_ref(&node)).unwrap();
    let db = Store::open(&path).unwrap();
    db.apply(&[Change::Put(orbist_store::Record {
        scope: Scope::Engine,
        key: "health/worker".into(),
        updated_at: 0,
        value: serde_json::json!({
            "samples": [],
            "outcomes": [
                {"attempt":{"id":1,"action":"Sleep","session":null},"at":1,"outcome":"Applied"},
                {"attempt":{"id":2,"action":"Wake","session":null},"at":2,"outcome":"Pending"},
                {"attempt":{"id":3,"action":"Sleep","session":null},"at":3,"outcome":"Pending"},
                {"attempt":{"id":4,"action":"Update","session":null},"at":4,"outcome":"Pending"}
            ],
            "drained": true, "disconnected": false, "ceiling": 2,
            "power":{"wake":true,"sleep":true,"hours":[9,18]}, "power_revision": 5
        }),
    })])
    .unwrap();
    drop(db);
    let mut db = Store::open(&path).unwrap();
    let history = host.history(&db, 5).unwrap();
    assert_eq!(
        project(orbist_protocol::cloud::Id::default(), &history).policy,
        orbist_protocol::cloud::PowerChange::default()
    );
    assert_eq!(history.outcomes[0].outcome, Outcome::Applied);
    for record in &history.outcomes[1..3] {
        assert_eq!(record.outcome, Outcome::Deferred(Reason::Unsupported));
        assert_eq!(
            host.maintain(
                &mut db,
                record.attempt,
                5,
                || Activity::Idle,
                || Outcome::Applied
            )
            .unwrap(),
            record.outcome
        );
    }
    host.receive(&mut db, sample(1, 1), 6).unwrap();
    drop(db);
    let db = Store::open(&path).unwrap();
    let raw = &db.records(Scope::Engine).unwrap()[0].value;
    assert_eq!(
        raw["power"],
        serde_json::json!({"wake":false,"sleep":false,"hours":null})
    );
    assert_eq!(raw["outcomes"][2]["outcome"]["Deferred"], "Unsupported");
    let history = host.history(&db, 6).unwrap();
    assert_eq!(history.outcomes[3].outcome, Outcome::Pending);
    assert!(history.drained);
    assert_eq!(history.ceiling, Some(2));
    assert_eq!(history.power_revision, 5);
}

#[test]
fn usage_is_separate() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Store::open(&tmp.path().join("db")).unwrap();
    let ledger = orbist_cloud::Ledger::memory().unwrap();
    let limits = usage(&db, &ledger, "account", 1).unwrap();
    assert_eq!(limits.service.len(), orbist_cloud::Resource::ALL.len());
    assert_eq!(
        limits.provider.allowance,
        orbist_engine::execution::Allowance::Unknown
    );
}
