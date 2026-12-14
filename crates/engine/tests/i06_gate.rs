#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::collections::BTreeMap;

use orbist_domain::{projects::NavigationTarget, recovery::EffectOutcome};
use orbist_engine::execution::{
    Admission, Consent, Custodian, CustodyError, EffectError, ExternalService, Handle, Hook,
    Refused, Request, Scrubber, SystemInstall, approve, bracket, commit, effect, held_reason, hold,
    invoke, permit, queue, queued, reconcile, redeem, revise_policy, revoke_always, withhold,
};
use orbist_fleet::{Coordinator, Installer, OrderError, expire, revoke};
use orbist_policy::{Lifetime, Operation, Permission, Review};
use orbist_engine::{desktop::Journal, work};
use orbist_protocol::{Capture, Command, NodeKey, PeerIdentity, RequestId, TailnetId, Timestamp};
use orbist_store::Store;
use secrecy::SecretString;

const ACTION: &str = "mcp.report";

#[derive(Default)]
struct Tool {
    calls: Vec<String>,
    installed: Option<String>,
}

impl ExternalService for Tool {
    fn invoke(&mut self, effect: &str, _operation: &str) -> Option<String> {
        self.calls.push(effect.to_owned());
        Some("done".to_owned())
    }

    fn reconcile(&mut self, _effect: &str) -> (EffectOutcome, Option<String>) {
        (EffectOutcome::ConfirmedNotApplied, None)
    }
}

impl Installer for Tool {
    fn installed(&self, _name: &str) -> Option<String> {
        self.installed.clone()
    }

    fn install(&mut self, name: &str, value: &str) {
        self.calls.push(name.to_owned());
        self.installed = Some(value.to_owned());
    }
}

struct Quiet;

impl Hook for Quiet {
    fn before(&mut self, _operation: &str) -> Result<(), String> {
        Ok(())
    }

    fn after(&mut self, _operation: &str, _result: &str) -> Result<(), String> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
enum Adapter {
    Tool,
    System,
    Retry,
    Hooked,
    Secret,
}

const ADAPTERS: [Adapter; 5] = [
    Adapter::Tool,
    Adapter::System,
    Adapter::Retry,
    Adapter::Hooked,
    Adapter::Secret,
];

#[derive(Clone, Copy, Debug)]
enum Spoil {
    Revoked,
    Expired,
    PolicyRevised,
    ScopeChanged,
    Denied,
    Consent(Consent),
    Stranger,
    Foreign,
    Repinned,
}

const SPOILS: [Spoil; 12] = [
    Spoil::Revoked,
    Spoil::Expired,
    Spoil::PolicyRevised,
    Spoil::ScopeChanged,
    Spoil::Denied,
    Spoil::Consent(Consent::Withheld),
    Spoil::Consent(Consent::Denied),
    Spoil::Consent(Consent::Timeout),
    Spoil::Consent(Consent::Unavailable),
    Spoil::Stranger,
    Spoil::Foreign,
    Spoil::Repinned,
];

struct World {
    home: Coordinator,
    journal: Store,
    tool: Tool,
    custodian: Custodian,
    operation: Operation,
    peer: PeerIdentity,
}

fn operation(destination: &str, policy_revision: u64) -> Operation {
    Operation {
        actor: "worker".to_owned(),
        project: "alpha".to_owned(),
        task: "t".to_owned(),
        attempt: "1".to_owned(),
        step: "report".to_owned(),
        pin: "node-home".to_owned(),
        selection: "local".to_owned(),
        action: ACTION.to_owned(),
        command_revision: 1,
        inputs: BTreeMap::new(),
        data_version: "1".to_owned(),
        scope: "report".to_owned(),
        destination: destination.to_owned(),
        policy_revision,
        config_revision: 1,
        secrets: BTreeMap::new(),
    }
}

impl World {
    fn new(name: &str) -> Self {
        let home = support::home(&support::scratch(&format!("{name}-home")));
        let path = support::scratch(name);
        let peer = home.identity().clone();
        let mut custodian = Custodian::default();
        custodian.hold("token", SecretString::from("value".to_owned()));
        Self {
            home,
            journal: Store::open(&path.join("orbist.redb")).unwrap(),
            tool: Tool::default(),
            custodian,
            operation: operation("forge", 1),
            peer,
        }
    }

    fn grant(&mut self, lifetime: Lifetime) {
        let grant = Review::of(self.operation.clone())
            .approve(&self.operation, lifetime)
            .unwrap();
        approve(&mut self.journal, "effect", &grant).unwrap();
    }

    fn spoil(&mut self, spoil: Spoil) {
        match spoil {
            Spoil::Revoked => revoke(&mut self.journal, "effect").unwrap(),
            Spoil::Expired => expire(&mut self.journal, "effect", 5).unwrap(),
            Spoil::PolicyRevised => {
                revise_policy(&mut self.journal, ACTION).unwrap();
            }
            Spoil::ScopeChanged => "elsewhere".clone_into(&mut self.operation.destination),
            Spoil::Repinned => "node-elsewhere".clone_into(&mut self.operation.pin),
            Spoil::Denied => permit(&mut self.journal, ACTION, Permission::Deny).unwrap(),
            Spoil::Consent(outcome) => {
                withhold(&mut self.journal, "effect", outcome).unwrap();
            }
            Spoil::Stranger => self.peer.node_key = NodeKey("node-stranger".to_owned()),
            Spoil::Foreign => self.peer.tailnet_id = TailnetId("other".to_owned()),
        }
    }

    fn attempt(&mut self, adapter: Adapter) -> Result<(), Refused> {
        let request = Request {
            effect: "effect",
            operation: &self.operation,
            peer: &self.peer,
            now: 5,
        };
        match adapter {
            Adapter::Tool | Adapter::Retry => {
                if let Admission::Invoke(committed) =
                    commit(&mut self.journal, &self.home, &request)?
                {
                    invoke(&mut self.journal, &mut self.tool, committed)?;
                }
            }
            Adapter::System => {
                if let Admission::Invoke(committed) =
                    commit(&mut self.journal, &self.home, &request)?
                {
                    let mut system = SystemInstall {
                        installer: &mut self.tool,
                        name: "toolchain",
                        version: "v2",
                    };
                    invoke(&mut self.journal, &mut system, committed)?;
                }
            }
            Adapter::Hooked => {
                let (home, tool) = (&self.home, &mut self.tool);
                let scrubber = Scrubber::new([]).unwrap();
                let mut refused = None;
                let outcome = bracket(
                    &mut self.journal,
                    &scrubber,
                    &mut Quiet,
                    "effect",
                    "report",
                    |journal| match commit(journal, home, &request) {
                        Ok(Admission::Invoke(committed)) => invoke(journal, tool, committed),
                        Ok(Admission::Recorded(result)) => Ok(result),
                        Err(refusal) => {
                            refused = Some(refusal);
                            Err(EffectError::Held)
                        }
                    },
                );
                if let Some(refusal) = refused {
                    return Err(refusal);
                }
                outcome.map_err(|_| Refused::Effect(EffectError::Held))?;
            }
            Adapter::Secret => {
                let handle = Handle {
                    secret: "token".to_owned(),
                    recipient: self.peer.node_key.clone(),
                    scope: "t".to_owned(),
                    expires_at: Timestamp(u64::MAX),
                };
                redeem(
                    &self.journal,
                    &request,
                    &mut self.custodian,
                    &self.home,
                    "t",
                    &handle,
                )?;
                self.tool.calls.push("redeemed".to_owned());
            }
        }
        Ok(())
    }

    fn prepare_retry(&mut self) {
        let request = Request {
            effect: "effect",
            operation: &self.operation,
            peer: &self.peer,
            now: 4,
        };
        let admission = commit(&mut self.journal, &self.home, &request).unwrap();
        assert!(matches!(admission, Admission::Invoke(_)));
        reconcile(&mut self.journal, &mut self.tool, "effect").unwrap();
    }
}

fn expected(adapter: Adapter, spoil: Spoil, refusal: &Refused) -> bool {
    match spoil {
        Spoil::Repinned => matches!(refusal, Refused::Pin),
        Spoil::Revoked => matches!(refusal, Refused::Order(OrderError::Revoked)),
        Spoil::Expired => matches!(refusal, Refused::Order(OrderError::Expired)),
        Spoil::PolicyRevised => matches!(refusal, Refused::Stale),
        Spoil::ScopeChanged => matches!(refusal, Refused::Order(OrderError::OutOfScope)),
        Spoil::Denied => matches!(refusal, Refused::Denied),
        Spoil::Consent(outcome) => {
            matches!(refusal, Refused::Consent(found) if *found == outcome)
        }
        Spoil::Stranger if matches!(adapter, Adapter::Secret) => {
            matches!(refusal, Refused::Custody(CustodyError::Enrollment))
        }
        Spoil::Foreign if matches!(adapter, Adapter::Secret) => {
            matches!(refusal, Refused::Custody(CustodyError::Tailnet))
        }
        Spoil::Stranger | Spoil::Foreign => matches!(refusal, Refused::Unverifiable),
    }
}

#[test]
fn every_adapter_is_refused_before_execution() {
    for (row, adapter) in ADAPTERS.into_iter().enumerate() {
        for (column, spoil) in SPOILS.into_iter().enumerate() {
            let mut world = World::new(&format!("gate-{row}-{column}"));
            queue(&mut world.journal, "effect").unwrap();
            world.grant(Lifetime::Once);
            let retried = matches!(adapter, Adapter::Retry);
            if retried {
                world.prepare_retry();
            }
            let waiting = queued(&world.journal).unwrap();
            let trail = effect(&world.journal, "effect").unwrap();
            world.spoil(spoil);

            let refusal = world.attempt(adapter).unwrap_err();

            assert!(
                expected(adapter, spoil, &refusal),
                "{adapter:?} {spoil:?} {refusal}"
            );
            assert_eq!(
                world.tool.calls,
                Vec::<String>::new(),
                "{adapter:?} {spoil:?}"
            );
            assert_eq!(world.custodian.history(), [], "{adapter:?} {spoil:?}");
            assert_eq!(queued(&world.journal).unwrap(), waiting);
            assert_eq!(effect(&world.journal, "effect").unwrap(), trail);
        }
    }
}

#[test]
fn every_adapter_runs_under_a_live_grant() {
    for (row, adapter) in ADAPTERS.into_iter().enumerate() {
        let mut world = World::new(&format!("live-{row}"));
        world.grant(Lifetime::Once);
        if matches!(adapter, Adapter::Retry) {
            world.prepare_retry();
        }
        if matches!(adapter, Adapter::Secret) {
            continue;
        }
        world.attempt(adapter).unwrap();
        assert_eq!(world.tool.calls.len(), 1, "{adapter:?}");
    }
}

#[test]
fn an_ungranted_effect_needs_a_stored_allow() {
    let mut world = World::new("ungranted");
    assert!(matches!(
        world.attempt(Adapter::Tool),
        Err(Refused::Order(OrderError::Unknown))
    ));
    permit(&mut world.journal, ACTION, Permission::Allow).unwrap();
    assert!(matches!(world.attempt(Adapter::Tool), Err(Refused::Stale)));
    world.operation = operation("forge", 2);
    world.attempt(Adapter::Tool).unwrap();
    assert_eq!(world.tool.calls, ["effect"]);
}

#[test]
fn a_revoked_always_grant_stops_covering_the_operation() {
    let mut world = World::new("always-revoked");
    world.grant(Lifetime::Always);
    revoke_always(&mut world.journal, &world.operation).unwrap();
    assert!(world.attempt(Adapter::Tool).is_err());
    assert_eq!(world.tool.calls, Vec::<String>::new());
}

#[test]
fn an_always_grant_releases_the_identical_held_operation() {
    let mut world = World::new("release");
    let other = operation("elsewhere", 1);
    for (task, id, held) in [("t", "effect", &world.operation), ("u", "other", &other)] {
        queue(&mut world.journal, id).unwrap();
        withhold(&mut world.journal, id, Consent::Timeout).unwrap();
        hold(&mut world.journal, task, id, held, Consent::Timeout).unwrap();
    }
    assert_eq!(queued(&world.journal).unwrap(), ["t", "u"]);

    let grant = Review::of(world.operation.clone())
        .approve(&world.operation, Lifetime::Always)
        .unwrap();
    approve(&mut world.journal, "later", &grant).unwrap();

    assert_eq!(queued(&world.journal).unwrap(), ["effect", "u"]);
    assert_eq!(held_reason(&world.journal, "t").unwrap(), None);
    assert!(held_reason(&world.journal, "u").unwrap().is_some());
    world.attempt(Adapter::Tool).unwrap();
    assert_eq!(world.tool.calls, ["effect"]);
}

#[test]
fn queued_effects_stay_out_of_task_history() {
    let mut home = support::home(&support::scratch("queue-keyspace"));
    let ask = Command::Ask {
        request: RequestId("request-1".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("fix".into()),
    };
    let task = work::submit(&mut home, "view", &ask)
        .unwrap()
        .unwrap()
        .task;
    work::close_task(&mut home, &task, 1).unwrap();
    queue(&mut Journal(&mut home), "install").unwrap();

    assert_eq!(work::retain_tasks(&mut home, 10).unwrap(), [task]);
    assert_eq!(queued(&Journal(&mut home)).unwrap(), ["install"]);
}
