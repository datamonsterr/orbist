use orbist_engine::execution::{
    Authority, Scrubbed, Scrubber, Vault, VaultError, permit, policy_revision, provider::*,
};
use orbist_policy::Permission;
use orbist_protocol::{NodeKey, PeerIdentity, Refusal, TailnetId, Timestamp};
use orbist_store::Store;
use orbist_system1::{Config, Failure, Question, Slot, Target};
use secrecy::{ExposeSecret, SecretString};
use serde_json::Value;
use std::cell::Cell;

#[derive(Debug, Default)]
pub struct Keys {
    pub missing: bool,
    pub locked: bool,
}

impl Vault for Keys {
    fn store(&self, _: &str, _: &SecretString) -> Result<(), VaultError> {
        unreachable!()
    }
    fn remove(&self, _: &str) -> Result<(), VaultError> {
        unreachable!()
    }
    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        if self.locked {
            return Err(VaultError("canary".into()));
        }
        Ok((!self.missing || name != "first").then(|| format!("key-{name}").into()))
    }
}

pub struct Home(pub PeerIdentity, pub Cell<bool>);
impl Authority for Home {
    fn identity(&self) -> &PeerIdentity {
        &self.0
    }
    fn now(&self) -> Timestamp {
        Timestamp(1)
    }
    fn confirms(&self, _: &PeerIdentity) -> Result<(), Refusal> {
        if self.1.get() {
            Err(Refusal::OutOfScope)
        } else {
            Ok(())
        }
    }
}

pub struct Wire<'a> {
    pub clock: &'a Cell<u32>,
    pub home: &'a Home,
    pub calls: Vec<(Value, u32)>,
    pub responses: Vec<Result<Value, Failure>>,
    pub revoke: bool,
}
impl Transport for Wire<'_> {
    fn post(
        &mut self,
        destination: &str,
        key: &SecretString,
        body: &Scrubbed,
        remaining_ms: u32,
        _: u32,
    ) -> Result<Value, Failure> {
        let name = destination
            .strip_prefix("https://")
            .unwrap()
            .strip_suffix(".invalid")
            .unwrap();
        assert_eq!(key.expose_secret(), format!("key-{name}"));
        self.calls.push((body.value().clone(), remaining_ms));
        self.clock.set(self.clock.get() + 10);
        if self.revoke {
            self.home.1.set(true);
        }
        self.responses.remove(0)
    }
}

pub struct Rig {
    pub expires_at: Option<u32>,
    _dir: tempfile::TempDir,
    pub journal: Store,
    pub home: Home,
    pub keys: Keys,
    pub config: Config,
    pub scope: Context,
    pub bindings: Vec<Binding>,
    pub paid: Vec<Paid>,
    pub scrubber: Scrubber,
}

pub fn rig(permission: Permission) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let mut journal = Store::open(&dir.path().join("gate")).unwrap();
    permit(&mut journal, ACTION, permission).unwrap();
    let peer = PeerIdentity {
        node_key: NodeKey("worker".into()),
        tailnet_id: TailnetId("net".into()),
        device_name: "worker".into(),
    };
    let scope = Context {
        source: orbist_engine::execution::Source::Managed,
        peer: peer.clone(),
        project: "proj".into(),
        session: "session".into(),
        operation: "op".into(),
        policy_revision: policy_revision(&journal, ACTION).unwrap(),
        computer_revision: 1,
        project_revision: 1,
    };
    let config = Config {
        enabled: true,
        chain: vec![
            Target::OpenRouterJev,
            Target::CloudflareClef,
            Target::CheapestSlotted,
        ],
        ..Config::default()
    };
    let bindings = config
        .chain
        .iter()
        .zip(["first", "second", "last"])
        .map(|(&target, name)| Binding {
            target,
            destination: format!("https://{name}.invalid"),
            model: name.into(),
            key: name.into(),
            revision: 1,
            slot: Slot {
                id: name.into(),
                estimated_micros: Some(4),
            },
            price_per_million: Some(250_000),
        })
        .collect();
    Rig {
        expires_at: None,
        _dir: dir,
        journal,
        home: Home(
            PeerIdentity {
                node_key: NodeKey("home".into()),
                ..peer
            },
            Cell::new(false),
        ),
        keys: Keys::default(),
        config,
        scope,
        bindings,
        paid: vec![],
        scrubber: Scrubber::new([SecretString::from("canary")]).unwrap(),
    }
}

impl Rig {
    pub fn run(
        &mut self,
        q: &Question,
        responses: Vec<Result<Value, Failure>>,
        revoke: bool,
    ) -> (Option<orbist_system1::Answer>, Vec<(Value, u32)>) {
        let clock = Cell::new(0);
        let mut wire = Wire {
            clock: &clock,
            home: &self.home,
            calls: vec![],
            responses,
            revoke,
        };
        let mut chain = Chain {
            journal: &mut self.journal,
            home: &self.home,
            context: &self.scope,
            config: &self.config,
            bindings: &self.bindings,
            authorize: &|_, _| {
                if self.expires_at.is_some_and(|at| clock.get() >= at) {
                    Err(Failure::Revoked)
                } else {
                    Ok(())
                }
            },
            vault: &self.keys,
            scrubber: &self.scrubber,
            transport: &mut wire,
            remaining_ms: &|| self.config.limits.deadline_ms.saturating_sub(clock.get()),
            record: &mut |receipt| self.paid.push(receipt),
        };
        (chain.run(q), wire.calls)
    }
}
pub fn choice() -> Question {
    Question::Choose {
        subject: "fix".into(),
        ids: vec!["a".into(), "b".into()],
    }
}
