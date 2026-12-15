use orbist_engine::execution::*;
use orbist_store::Store;
use orbist_system1::{Spend, savings};

#[derive(Default)]
struct Traffic(usize);
impl Outbound for Traffic {
    fn send(&mut self, _: Channel, _: &str, _: Scrubbed) {
        self.0 += 1;
    }
}

#[test]
fn reconcile_hook_usage() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut offline = Vec::new();
    let mut reporter = Reporter::default();
    let mut settings = Settings::default();
    settings.enable(Channel::Usage, "reports");
    let mut traffic = Traffic::default();
    let scrub = Scrubber::new([])?;
    for (machine, source) in [("a", Source::Managed), ("b", Source::Hook)] {
        let mut db = Store::open(&dir.path().join(machine))?;
        let operation = Operation {
            machine: machine.into(),
            project: "app".into(),
            session: "s".into(),
            operation: "run".into(),
            account: "shared".into(),
            source,
            timestamp: 5,
            revision: 1,
        };
        for receipt in [
            System1Receipt::Delivery {
                features: vec!["compress".into()],
                estimator: "utf8-v1".into(),
                savings: savings(&"x".repeat(400), &"y".repeat(80)),
            },
            System1Receipt::Attempt {
                id: "ask".into(),
                turn: Some("same".into()),
                provider: "p".into(),
                model: "m".into(),
                outcome: Ok(()),
                spend: Spend {
                    input: Some(8),
                    output: Some(2),
                    usd_micros: Some(12),
                },
                price_per_million: None,
            },
        ] {
            assert!(record_system1(&mut db, &operation, &receipt)?);
            offline.push(serde_json::to_vec(&(&operation, &receipt))?);
        }
        let totals = system1_totals(&db, 0..6, None)?;
        assert_eq!(totals.net, Some(70));
        reporter.record(
            &Usage {
                account: operation.account,
                provider: "p".into(),
                tokens: totals.tokens.unwrap_or_default(),
                time: 5,
            },
            &scrub,
            &settings,
        );
    }
    settings.disable(Channel::Usage);
    reporter.flush(&settings, &mut traffic);
    assert_eq!(traffic.0, 0);
    assert_eq!(reporter.totals().collect::<Vec<_>>(), [("shared", 20)]);
    for initial in [true, false] {
        let mut home = Store::open(&dir.path().join("home"))?;
        for bytes in &offline {
            let (op, receipt): (Operation, System1Receipt) = serde_json::from_slice(bytes)?;
            assert_eq!(record_system1(&mut home, &op, &receipt)?, initial);
        }
        assert_eq!(charges(&home, "shared")?.len(), 2);
        let totals = system1_totals(&home, 0..6, None)?;
        assert_eq!(
            (totals.saved, totals.tokens, totals.net, totals.usd_micros),
            (160, Some(20), Some(140), Some(24))
        );
        for source in [Source::Hook, Source::Managed] {
            assert_eq!(system1_totals(&home, 0..6, Some(source))?.net, Some(70));
        }
    }
    Ok(())
}
