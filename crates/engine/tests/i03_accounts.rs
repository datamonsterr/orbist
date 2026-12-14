#![allow(clippy::unwrap_used)]

use orbist_engine::execution::{Channel, Outbound, Reporter, Scrubbed, Scrubber, Settings, Usage};
use secrecy::SecretString;

const KEY: &str = "sk-raw-key-2718";

#[derive(Default)]
struct Sent(Vec<String>);

impl Outbound for Sent {
    fn send(&mut self, _channel: Channel, _destination: &str, body: Scrubbed) {
        self.0.push(body.value().to_string());
    }
}

fn usage(tokens: u64) -> Usage {
    Usage {
        provider: "codex".into(),
        account: format!("team {KEY}"),
        tokens,
        time: 1,
    }
}

#[test]
fn restrict_usage_reporting() {
    let scrubber = Scrubber::new([SecretString::from(KEY.to_owned())]).unwrap();
    let mut settings = Settings::default();
    settings.enable(Channel::Usage, "collector");
    let mut reporter = Reporter::default();
    let mut sent = Sent::default();

    reporter.record(&usage(10), &scrubber, &settings);
    settings.disable(Channel::Usage);
    reporter.record(&usage(20), &scrubber, &settings);
    reporter.flush(&settings, &mut sent);
    assert_eq!(sent.0.len(), 0);

    reporter.record(&usage(40), &scrubber, &settings);
    settings.enable(Channel::Usage, "collector");
    reporter.flush(&settings, &mut sent);
    assert_eq!(sent.0.len(), 0);

    reporter.record(&usage(5), &scrubber, &settings);
    settings.disable(Channel::Usage);
    settings.enable(Channel::Usage, "collector");
    reporter.flush(&settings, &mut sent);
    assert_eq!(sent.0.len(), 0);

    let totals: Vec<(&str, u64)> = reporter.totals().collect();
    assert_eq!(totals, [("team [masked]", 75)]);

    reporter.record(&usage(1), &scrubber, &settings);
    reporter.flush(&settings, &mut sent);
    assert_eq!(sent.0.len(), 1);
    assert!(!sent.0[0].contains(KEY));
}
