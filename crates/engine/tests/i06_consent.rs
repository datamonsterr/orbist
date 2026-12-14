#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod support;

use std::{error::Error, fmt};

use orbist_domain::recovery::EffectOutcome;
use orbist_engine::execution::{
    Answer, Channel, Hook, HookError, Outbound, PreviewStore, Refused, Request, Scrubbed, Scrubber,
    Settings, Surface, Surfaces, Withheld, approve, bracket, commit, deliver, post_failures,
    prepare, preview, submit,
};
use orbist_fleet::{Admission, ExternalService, OrderError, approvals, effect, expire, perform};
use orbist_policy::Permission;
use orbist_store::Store;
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

#[derive(Default)]
struct Tool(Vec<String>);

impl ExternalService for Tool {
    fn invoke(&mut self, effect: &str, _operation: &str) -> Option<String> {
        self.0.push(effect.to_owned());
        Some("done".into())
    }

    fn reconcile(&mut self, _effect: &str) -> (EffectOutcome, Option<String>) {
        (EffectOutcome::Uncertain, None)
    }
}

#[derive(Default)]
struct Script {
    veto: Option<String>,
    post: Option<String>,
    calls: Vec<&'static str>,
}

impl Hook for Script {
    fn before(&mut self, _operation: &str) -> Result<(), String> {
        self.calls.push("before");
        self.veto.clone().map_or(Ok(()), Err)
    }

    fn after(&mut self, _operation: &str, _result: &str) -> Result<(), String> {
        self.calls.push("after");
        self.post.clone().map_or(Ok(()), Err)
    }
}

#[test]
fn bracket_effect_hooks() {
    let scrubber = scrubber();
    let path = support::scratch("hooks");
    let mut journal = Store::open(&path.join("orbist.redb")).unwrap();
    let mut tool = Tool::default();
    let mut run = |journal: &mut Store, hooks: &mut Script, effect: &str| {
        bracket(journal, &scrubber, hooks, effect, "export", |journal| {
            perform(journal, &mut tool, effect, "export")
        })
    };

    let mut veto = Script {
        veto: Some(format!("blocked {CANARY}")),
        ..Script::default()
    };
    let Err(HookError::Vetoed(reason)) = run(&mut journal, &mut veto, "vetoed") else {
        unreachable!("the veto was ignored");
    };
    assert!(!reason.value().to_string().contains(CANARY));
    assert_eq!(veto.calls, ["before"]);

    let mut failing = Script {
        post: Some(format!("notify failed {CANARY}")),
        ..Script::default()
    };
    for _ in 0..2 {
        assert_eq!(run(&mut journal, &mut failing, "allowed").unwrap(), "done");
    }
    assert_eq!(failing.calls, ["before", "after"]);
    drop(journal);

    let journal = Store::open(&path.join("orbist.redb")).unwrap();
    let failures = post_failures(&journal, "allowed").unwrap();
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains("notify failed"));
    assert!(!failures[0].contains(CANARY));
    assert_eq!(tool.0, ["allowed"]);
}

#[test]
fn spend_and_intent_commit_together() {
    let path = support::scratch("gate");
    let mut journal = Store::open(&path.join("orbist.redb")).unwrap();
    let request = Request {
        effect: "export",
        scope: "report to forge",
        permission: Permission::Ask,
        now: 5,
        verified: true,
    };
    assert!(commit(&mut journal, &request).is_err());
    approve(&mut journal, "export", request.scope).unwrap();
    let changed = Request {
        scope: "report elsewhere",
        ..request
    };
    assert!(matches!(
        commit(&mut journal, &changed),
        Err(Refused::Order(OrderError::OutOfScope))
    ));
    let unverified = Request {
        verified: false,
        ..request
    };
    assert!(matches!(
        commit(&mut journal, &unverified),
        Err(Refused::Unverifiable)
    ));
    expire(&mut journal, "export", 5).unwrap();
    assert!(matches!(
        commit(&mut journal, &request),
        Err(Refused::Order(OrderError::Expired))
    ));
    expire(&mut journal, "export", 6).unwrap();
    let denied = Request {
        permission: Permission::Deny,
        ..request
    };
    assert!(matches!(
        commit(&mut journal, &denied),
        Err(Refused::Denied)
    ));
    assert!(matches!(
        commit(&mut journal, &request),
        Ok(Admission::Invoke(_))
    ));
    drop(journal);

    let mut journal = Store::open(&path.join("orbist.redb")).unwrap();
    assert!(approvals(&journal).unwrap()[0].1.spent);
    assert!(effect(&journal, "export").unwrap().is_some());
    assert!(matches!(
        commit(&mut journal, &request),
        Err(Refused::Order(OrderError::Spent))
    ));
}
