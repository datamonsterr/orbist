#![allow(clippy::unwrap_used, clippy::panic)]

#[allow(dead_code)]
mod support;

use std::{error::Error, fmt};

use orbist_domain::recovery::EffectOutcome;
use orbist_engine::execution::{
    Admission, Answer, Channel, Consent, EffectError, ExternalService, Hook, HookError, Outbound,
    PreviewStore, Refused, Request, Scrubbed, Scrubber, Settings, Surface, Surfaces, Withheld,
    approve, bracket, commit, deliver, effect, held_reason, hold, invoke, permit, policy_revision,
    post_failures, prepare, preview, queue, queued, submit, withhold,
};
use orbist_fleet::{Coordinator, OrderError, approvals};
use orbist_policy::{Grant, Lifetime, Operation, Permission, Review};
use orbist_protocol::PeerIdentity;
use orbist_store::Store;
use secrecy::SecretString;
use serde_json::{Map, Value, json};

fn operation(destination: &str, command_revision: u64) -> Operation {
    Operation {
        actor: "worker".to_owned(),
        project: "alpha".to_owned(),
        task: "t".to_owned(),
        attempt: "1".to_owned(),
        step: "report".to_owned(),
        pin: "node-home".to_owned(),
        selection: "local".to_owned(),
        action: "mcp.report".to_owned(),
        command_revision,
        inputs: std::collections::BTreeMap::new(),
        data_version: "1".to_owned(),
        scope: "report".to_owned(),
        destination: destination.to_owned(),
        policy_revision: 1,
        config_revision: 1,
        secrets: std::collections::BTreeMap::new(),
    }
}

fn granted(operation: &Operation, lifetime: Lifetime) -> Grant {
    Review::of(operation.clone())
        .approve(operation, lifetime)
        .unwrap()
}

fn asking<'a>(effect: &'a str, operation: &'a Operation, peer: &'a PeerIdentity) -> Request<'a> {
    Request {
        effect,
        operation,
        peer,
        now: 5,
    }
}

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

fn perform(
    journal: &mut Store,
    home: &Coordinator,
    tool: &mut Tool,
    effect: &str,
) -> Result<String, EffectError> {
    let mut operation = operation("forge", 1);
    permit(journal, &operation.action, Permission::Allow)?;
    operation.policy_revision = policy_revision(journal, &operation.action)?;
    let request = asking(effect, &operation, home.identity());
    match commit(journal, home, &request) {
        Ok(Admission::Invoke(committed)) => invoke(journal, tool, committed),
        Ok(Admission::Recorded(result)) => Ok(result),
        Err(Refused::Effect(error)) => Err(error),
        Err(refused) => panic!("{refused}"),
    }
}

#[test]
fn bracket_effect_hooks() {
    let scrubber = scrubber();
    let path = support::scratch("hooks");
    let home = support::home(&support::scratch("hooks-home"));
    let mut journal = Store::open(&path.join("orbist.redb")).unwrap();
    let mut tool = Tool::default();
    let mut run = |journal: &mut Store, hooks: &mut Script, effect: &str| {
        bracket(journal, &scrubber, hooks, effect, "export", |journal| {
            perform(journal, &home, &mut tool, effect)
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
    let home = support::home(&support::scratch("gate-home"));
    let peer = home.identity().clone();
    let mut journal = Store::open(&path.join("orbist.redb")).unwrap();
    let export = operation("forge", 1);
    let request = asking("export", &export, &peer);
    assert!(commit(&mut journal, &home, &request).is_err());
    approve(&mut journal, "export", &granted(&export, Lifetime::Once)).unwrap();
    assert!(matches!(
        commit(&mut journal, &home, &request),
        Ok(Admission::Invoke(_))
    ));
    drop(journal);

    let mut journal = Store::open(&path.join("orbist.redb")).unwrap();
    assert!(approvals(&journal).unwrap()[0].1.spent);
    assert!(effect(&journal, "export").unwrap().is_some());
    assert!(matches!(
        commit(&mut journal, &home, &request),
        Err(Refused::Order(OrderError::Spent))
    ));
}

#[test]
fn always_allow_covers_only_the_reviewed_command_revision() {
    let path = support::scratch("always");
    let home = support::home(&support::scratch("always-home"));
    let peer = home.identity().clone();
    let mut journal = Store::open(&path.join("orbist.redb")).unwrap();
    let reviewed = operation("forge", 1);
    let revised = operation("forge", 2);

    assert!(
        Review::of(reviewed.clone())
            .approve(&revised, Lifetime::Always)
            .is_err()
    );
    approve(&mut journal, "first", &granted(&reviewed, Lifetime::Always)).unwrap();

    for effect in ["first", "second"] {
        assert!(matches!(
            commit(&mut journal, &home, &asking(effect, &reviewed, &peer)),
            Ok(Admission::Invoke(_))
        ));
    }
    assert!(matches!(
        commit(&mut journal, &home, &asking("third", &revised, &peer)),
        Err(Refused::Order(OrderError::Unknown))
    ));
}

#[test]
fn a_once_grant_is_spent_by_one_effect() {
    let path = support::scratch("once");
    let home = support::home(&support::scratch("once-home"));
    let peer = home.identity().clone();
    let mut journal = Store::open(&path.join("orbist.redb")).unwrap();
    let reviewed = operation("forge", 1);
    approve(&mut journal, "first", &granted(&reviewed, Lifetime::Once)).unwrap();

    assert!(matches!(
        commit(&mut journal, &home, &asking("second", &reviewed, &peer)),
        Err(Refused::Order(OrderError::Unknown))
    ));
    assert!(matches!(
        commit(&mut journal, &home, &asking("first", &reviewed, &peer)),
        Ok(Admission::Invoke(_))
    ));
}

#[test]
fn a_withheld_consent_holds_the_task_until_a_grant_arrives() {
    let path = support::scratch("withheld");
    let home = support::home(&support::scratch("withheld-home"));
    let peer = home.identity().clone();
    let mut journal = Store::open(&path.join("orbist.redb")).unwrap();
    let reviewed = operation("forge", 1);
    queue(&mut journal, "install").unwrap();
    withhold(&mut journal, "install", Consent::Timeout).unwrap();

    assert!(matches!(
        commit(&mut journal, &home, &asking("install", &reviewed, &peer)),
        Err(Refused::Consent(Consent::Timeout))
    ));
    hold(&mut journal, "t", "install", &reviewed, Consent::Timeout).unwrap();
    assert_eq!(queued(&journal).unwrap(), ["t"]);
    assert_eq!(held_reason(&journal, "t").unwrap().unwrap(), "timeout");

    approve(&mut journal, "install", &granted(&reviewed, Lifetime::Once)).unwrap();
    assert_eq!(queued(&journal).unwrap(), ["install"]);
    assert!(matches!(
        commit(&mut journal, &home, &asking("install", &reviewed, &peer)),
        Ok(Admission::Invoke(_))
    ));
}
