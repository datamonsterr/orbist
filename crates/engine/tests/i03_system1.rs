#![allow(clippy::unwrap_used)]
use orbist_engine::execution::{
    Operation, Source, System1Receipt as Receipt, charges, record_system1, spend, system1_totals,
};
use orbist_store::Store;
use orbist_system1::{Failure, Spend, savings};
fn op() -> Operation {
    Operation {
        machine: "desk".into(),
        account: "login".into(),
        project: "1".into(),
        session: "s".into(),
        operation: "op".into(),
        source: Source::Proxy,
        timestamp: 10,
        revision: 3,
    }
}
fn attempt(id: &str, price: Option<u64>) -> Receipt {
    Receipt::Attempt {
        id: id.into(),
        turn: Some(format!("turn-{id}")),
        provider: "provider".into(),
        model: "model".into(),
        outcome: if price.is_some() {
            Err(Failure::Invalid)
        } else {
            Ok(())
        },
        spend: Spend {
            input: Some(10),
            output: Some(2),
            usd_micros: price,
        },
        price_per_million: None,
    }
}
#[test]
fn deduplicate_transforms() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("db");
    for source in [Source::Proxy, Source::Hook, Source::Proxy] {
        let mut db = Store::open(&path).unwrap();
        let op = Operation { source, ..op() };
        record_system1(
            &mut db,
            &op,
            &Receipt::Delivery {
                features: vec!["compress".into()],
                estimator: "utf8-v1".into(),
                savings: savings(&"a".repeat(480), &"a".repeat(160)),
            },
        )
        .unwrap();
        record_system1(&mut db, &op, &attempt("1", Some(3))).unwrap();
        spend(&mut db, "login", "turn-1", 12).unwrap();
        assert_eq!(charges(&db, "login").unwrap().len(), 1);
        let totals = system1_totals(&db, 0..11, None).unwrap();
        assert_eq!(
            (totals.saved, totals.net, totals.usd_micros),
            (80, Some(68), Some(3))
        );
        assert_eq!(system1_totals(&db, 0..10, None).unwrap().saved, 0);
        assert_eq!(
            system1_totals(&db, 0..11, Some(Source::Hook))
                .unwrap()
                .saved,
            0
        );
    }
}
#[test]
fn account_failed_attempts() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&tmp.path().join("db")).unwrap();
    for a in [attempt("1", Some(3)), attempt("2", None)] {
        record_system1(&mut db, &op(), &a).unwrap();
    }
    assert_eq!(charges(&db, "login").unwrap().len(), 2);
    let t = system1_totals(&db, 0..11, None).unwrap();
    assert_eq!((t.tokens, t.net, t.usd_micros), (Some(24), Some(-24), None));
}

#[test]
fn separate_origins_even_if_turn_ids_collide() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&tmp.path().join("db")).unwrap();
    let mut operation = op();
    for machine in ["desk", "laptop"] {
        machine.clone_into(&mut operation.machine);
        assert!(record_system1(&mut db, &operation, &attempt("1", Some(3))).unwrap());
    }
    assert_eq!(charges(&db, "login").unwrap().len(), 2);
    assert_eq!(system1_totals(&db, 0..11, None).unwrap().tokens, Some(24));
}
