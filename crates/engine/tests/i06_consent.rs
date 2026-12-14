#![allow(clippy::unwrap_used)]

use std::{error::Error, fmt};

use orbist_engine::execution::{
    Answer, Channel, Outbound, PreviewStore, Scrubbed, Scrubber, Settings, Surface, Surfaces,
    Withheld, deliver, prepare, preview, submit,
};
use secrecy::SecretString;
use serde_json::{Map, Value, json};

const CANARY: &str = "sk-canary-314159";
const OTHER: &str = "159-second-canary";

fn scrubber() -> Scrubber {
    Scrubber::new([CANARY, OTHER, ""].map(|secret| SecretString::from(secret.to_owned()))).unwrap()
}

#[derive(Debug)]
struct Nested(String, Option<Box<Nested>>);

impl fmt::Display for Nested {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for Nested {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.1.as_deref().map(|inner| inner as _)
    }
}

#[derive(Default)]
struct Recorded(Vec<(Surface, String)>);

impl Surfaces for Recorded {
    fn write(&mut self, surface: Surface, body: &Scrubbed) {
        self.0.push((surface, body.value().to_string()));
    }
}

#[derive(Default)]
struct Sent(Vec<(Channel, String, Value)>);

impl Outbound for Sent {
    fn send(&mut self, channel: Channel, destination: &str, body: Scrubbed) {
        self.0
            .push((channel, destination.to_owned(), body.value().clone()));
    }
}

#[test]
fn scrub_all_surfaces() {
    let scrubber = scrubber();
    let arguments = json!({
        "command": ["login", format!("--token={CANARY}")],
        format!("env-{CANARY}"): { "deep": [[format!("{CANARY}{CANARY}")]] },
        "overlap": "sk-canary-314159-second-canary",
        "number": 3,
    });
    let error = Nested(
        "request failed".into(),
        Some(Box::new(Nested(format!("bad header {CANARY}"), None))),
    );
    let bodies = [
        scrubber.value(&arguments),
        scrubber.error(&error),
        scrubber.text(&format!("hook printed {OTHER}")),
    ];
    let mut recorded = Recorded::default();
    for surface in Surface::ALL {
        for body in &bodies {
            recorded.write(surface, body);
        }
    }
    assert_eq!(recorded.0.len(), Surface::ALL.len() * bodies.len());
    for (surface, written) in &recorded.0 {
        for leak in [CANARY, OTHER, "canary", "314"] {
            assert!(!written.contains(leak), "{surface:?}: {written}");
        }
    }
    assert!(recorded.0[1].1.contains("request failed"));
    assert!(recorded.0[0].1.contains("--token="));
}

fn fields() -> Map<String, Value> {
    Channel::ALL
        .into_iter()
        .flat_map(Channel::baseline)
        .chain(&["environment", "home_folder", "api_key"])
        .map(|field| ((*field).to_owned(), json!(format!("{field} {CANARY}"))))
        .collect()
}

struct Disk {
    full: bool,
    saved: u64,
}

impl PreviewStore for Disk {
    fn save(&mut self, _body: &Scrubbed) -> Option<u64> {
        if self.full {
            return None;
        }
        self.saved += 1;
        Some(self.saved)
    }
}

#[test]
fn limit_telemetry_fields() {
    let scrubber = scrubber();
    let mut settings = Settings::default();
    for channel in Channel::ALL {
        assert!(prepare(&scrubber, &settings, channel, &fields()).is_none());
    }
    for channel in Channel::ALL {
        settings.enable(channel, "intended");
    }
    settings.disable(Channel::Push);
    let mut sent = Sent::default();
    let mut disk = Disk {
        full: false,
        saved: 0,
    };
    for channel in Channel::ALL {
        let Some(report) = prepare(&scrubber, &settings, channel, &fields()) else {
            assert_eq!(channel, Channel::Push);
            continue;
        };
        if channel.needs_preview() {
            assert_eq!(
                deliver(report.clone(), &settings, &mut sent),
                Err(Withheld::Unanswered)
            );
            let shown = preview(report, &mut disk).unwrap();
            let answer = Answer::Approve(shown.id());
            submit(shown, Some(answer), &settings, &mut sent).unwrap();
        } else {
            deliver(report, &settings, &mut sent).unwrap();
        }
    }
    assert_eq!(sent.0.len(), Channel::ALL.len() - 1);
    for (channel, destination, body) in &sent.0 {
        assert_eq!(destination, "intended");
        let mut expected = channel.baseline().to_vec();
        expected.sort_unstable();
        let found: Vec<&str> = body
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(found, expected);
        assert!(!body.to_string().contains(CANARY));
    }

    let report = prepare(&scrubber, &settings, Channel::Usage, &fields()).unwrap();
    settings.enable(Channel::Usage, "elsewhere");
    assert_eq!(
        deliver(report, &settings, &mut sent),
        Err(Withheld::Revoked)
    );
    assert_eq!(sent.0.len(), Channel::ALL.len() - 1);
}

#[test]
fn handle_preview_failure() {
    let scrubber = scrubber();
    let mut settings = Settings::default();
    settings.enable(Channel::Feedback, "intended");
    let report = || prepare(&scrubber, &settings, Channel::Feedback, &fields()).unwrap();
    let mut sent = Sent::default();
    let mut disk = Disk {
        full: true,
        saved: 0,
    };
    assert_eq!(
        preview(report(), &mut disk).err(),
        Some(Withheld::PreviewFailed)
    );
    disk.full = false;
    let first = preview(report(), &mut disk).unwrap();
    let stale = Answer::Approve(first.id());
    assert_eq!(
        submit(first, None, &settings, &mut sent),
        Err(Withheld::Unanswered)
    );
    for (answer, refusal) in [
        (Answer::Decline, Withheld::Declined),
        (stale, Withheld::Unanswered),
    ] {
        let shown = preview(report(), &mut disk).unwrap();
        assert_eq!(
            submit(shown, Some(answer), &settings, &mut sent),
            Err(refusal)
        );
    }
    assert_eq!(sent.0.len(), 0);
    let retry = preview(report(), &mut disk).unwrap();
    let answer = Answer::Approve(retry.id());
    submit(retry, Some(answer), &settings, &mut sent).unwrap();
    assert_eq!(sent.0.len(), 1);
}
