#![allow(clippy::expect_used)]

mod common;

use common::{assert_seen, click, open_settings};
use gpui::TestAppContext;
use orbist_desktop::{fixture::FixtureWorkspace, pages::SettingsTab};
#[gpui::test]
fn show_savings_strip(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Usage);
    assert_seen(
        cx,
        &[
            "System 1 savings",
            "Estimated subscription savings · 6.8M tokens",
            "System 1 spend · 890k tokens · $0.14",
            "Orbist + 3 CLIs",
        ],
    );
    click(cx, "Period: 7 days");
    assert_seen(cx, &["Estimated subscription savings · 1.6M tokens"]);
    assert_seen(cx, &["Orbist + 1 CLI"]);
    click(cx, "Savings source: CLI hooks");
    assert_seen(
        cx,
        &[
            "Estimated subscription savings · 80 tokens",
            "System 1 spend · 12 tokens · $0.01",
            "Net · 68 tokens",
            "Claude",
        ],
    );
    click(cx, "Period: 90 days");
    assert_seen(cx, &["Price unknown", "Net incomplete"]);
    click(cx, "Savings source: Orbist");
    assert_seen(cx, &["Net · 16.7M tokens"]);
}

#[cfg(unix)]
mod live {
    use std::rc::Rc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use gpui::TestAppContext;
    use orbist_desktop::live::LiveWorkspace;
    use orbist_desktop::pages::SettingsTab;
    use orbist_engine::desktop::Journal;
    use orbist_engine::execution::{Operation, Programs, Source, System1Receipt, record_system1};
    use orbist_system1::{Savings, Spend};

    use crate::common::{assert_seen, click, open_with, press, served::Served, show_settings};

    const DAY: u64 = 86_400_000;

    fn now_millis() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }

    fn op(
        account: &str,
        session: &str,
        operation: &str,
        source: Source,
        timestamp: u64,
    ) -> Operation {
        Operation {
            machine: "embedded".into(),
            project: "global".into(),
            account: account.into(),
            session: session.into(),
            operation: operation.into(),
            source,
            timestamp,
            revision: 1,
        }
    }

    fn seed_receipts(served: &Served, now: u64) {
        served.seed(move |home| {
            let mut journal = Journal(home);
            let managed = op("work", "s1", "op1", Source::Managed, now);
            let hook = op("claude-work", "s2", "op2", Source::Hook, now);
            let old = op(
                "claude-work",
                "s3",
                "op3",
                Source::Hook,
                now.saturating_sub(45 * DAY),
            );
            for (operation, receipt) in [
                (
                    managed.clone(),
                    System1Receipt::Delivery {
                        features: vec!["compress".into()],
                        estimator: "utf8-v1".into(),
                        savings: Savings {
                            before: 2_600_000,
                            after: 1_000_000,
                            saved: 1_600_000,
                        },
                    },
                ),
                (
                    managed,
                    System1Receipt::Attempt {
                        id: "a1".into(),
                        turn: None,
                        provider: "cloudflare".into(),
                        model: "clef".into(),
                        outcome: Ok(()),
                        spend: Spend {
                            input: Some(200_000),
                            output: Some(10_000),
                            usd_micros: Some(24_000),
                        },
                        price_per_million: Some(100_000),
                    },
                ),
                (
                    hook.clone(),
                    System1Receipt::Delivery {
                        features: vec!["claude".into(), "compress".into()],
                        estimator: "utf8-v1".into(),
                        savings: Savings {
                            before: 120,
                            after: 40,
                            saved: 80,
                        },
                    },
                ),
                (
                    hook,
                    System1Receipt::Attempt {
                        id: "a2".into(),
                        turn: None,
                        provider: "openrouter".into(),
                        model: "jev".into(),
                        outcome: Ok(()),
                        spend: Spend {
                            input: Some(10),
                            output: Some(2),
                            usd_micros: Some(10_000),
                        },
                        price_per_million: Some(100_000),
                    },
                ),
                (
                    old.clone(),
                    System1Receipt::Delivery {
                        features: vec!["claude".into()],
                        estimator: "utf8-v1".into(),
                        savings: Savings {
                            before: 200_040,
                            after: 40,
                            saved: 200_000,
                        },
                    },
                ),
                (
                    old,
                    System1Receipt::Attempt {
                        id: "a3".into(),
                        turn: None,
                        provider: "openrouter".into(),
                        model: "jev".into(),
                        outcome: Ok(()),
                        spend: Spend {
                            input: None,
                            output: None,
                            usd_micros: None,
                        },
                        price_per_million: None,
                    },
                ),
            ] {
                record_system1(&mut journal, &operation, &receipt).expect("record system1");
            }
        });
    }

    #[gpui::test]
    fn show_live_savings_strip(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let served = Served::new(dir.path(), Programs::none());
        seed_receipts(&served, now_millis());
        let (shell, cx) = open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&served))));
        press(cx, "enter");
        show_settings(&shell, cx, SettingsTab::Usage);
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(2400.0)));
        assert_seen(
            cx,
            &[
                "System 1 savings",
                "Estimated subscription savings · 1.6M tokens",
                "Orbist + 1 CLI",
            ],
        );
        click(cx, "Period: 7 days");
        assert_seen(
            cx,
            &[
                "Estimated subscription savings · 1.6M tokens",
                "Orbist + 1 CLI",
            ],
        );
        click(cx, "Savings source: CLI hooks");
        assert_seen(
            cx,
            &[
                "Estimated subscription savings · 80 tokens",
                "System 1 spend · 12 tokens · $0.01",
                "Net · 68 tokens",
                "Claude",
            ],
        );
        click(cx, "Period: 90 days");
        assert_seen(cx, &["Price unknown", "Net incomplete"]);
        click(cx, "Savings source: Orbist");
        assert_seen(cx, &["Net · 1.4M tokens", "Orbist only"]);
    }
}
