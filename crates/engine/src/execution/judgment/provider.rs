mod hosted;
mod transport;

use super::{Judge, judge};
use crate::{
    execution::{
        Authority, Channel, Outbound, Refused, Request, Scrubbed, Scrubber, Settings, Vault,
        deliver, gate::check_disclosure, perform, prepare,
    },
    work::spec_digest,
};
pub use hosted::{BINDINGS, CA, Local, Session, bindings, transport as https, with_chain};
use orbist_fleet::{Durable, OrderError, ReplicaError};
use orbist_policy::Operation;
use orbist_protocol::PeerIdentity;
use orbist_routing::routes::{Mode, Outcome, Route};
use orbist_system1::{
    Answer, Attempt, AttemptContext, Candidate, Config, Failure, Provider, Question, Slot, Spend,
    Target, Tier, cheapest, decide, shortlist,
};
use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;
use serde_json::json;
use std::cell::Cell;
pub use transport::{Https, Transport, decode};

pub const ACTION: &str = "system1.provider";

#[derive(Clone, PartialEq, Serialize)]
pub struct Binding {
    pub target: Target,
    pub destination: String,
    pub model: String,
    pub key: String,
    pub revision: u64,
    pub slot: Slot,
    pub price_per_million: Option<u64>,
}

fn looks_like_jwt(value: &str) -> bool {
    orbist_trace::skip!("Pure shape check on a credential candidate; the value is never traced");
    if value.starts_with("eyJ") {
        return true;
    }
    let mut parts = value.split('.');
    matches!((parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(first), Some(second), Some(third), None)
            if first.starts_with("ey") && first.len() >= 10 && second.len() >= 10 && third.len() >= 10)
}

fn valid_api_key(raw: &str) -> bool {
    orbist_trace::skip!("Pure validation of a credential candidate; the value is never traced");
    !raw.is_empty()
        && raw.len() <= 4096
        && raw
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b':' | b'"' | b'\''))
        && !looks_like_jwt(raw)
        && !["sess-", "rt_", "1//", "ya29.", "aq.", "oauth", "at_"]
            .iter()
            .any(|prefix| {
                raw.get(..prefix.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
            })
}

impl Binding {
    fn valid(&self) -> bool {
        orbist_trace::skip!("Pure validation of a provider binding configuration");
        self.destination
            .parse::<ureq::http::Uri>()
            .is_ok_and(|uri| uri.scheme_str() == Some("https") && uri.host().is_some())
            && !self.destination.contains(['@', '#', '?'])
            && [&self.key, &self.model, &self.slot.id]
                .iter()
                .all(|s| !s.trim().is_empty())
    }

    fn token(&self, vault: &dyn Vault) -> Result<SecretString, Failure> {
        orbist_trace::skip!("Loads a credential from the vault; the credential is never traced");
        let key = vault
            .load(&self.key)
            .ok()
            .flatten()
            .ok_or(Failure::MissingKey)?;
        valid_api_key(key.expose_secret())
            .then_some(key)
            .ok_or(Failure::MissingKey)
    }
}

pub fn store_token(
    data: &std::path::Path,
    name: &str,
    input: Option<String>,
) -> std::io::Result<()> {
    orbist_trace::skip!(
        "Stores a provider credential; nothing about the secret or its input may be traced"
    );
    let token = input.map(SecretString::from);
    if !bindings(data)
        .iter()
        .any(|binding| binding.key == name && binding.valid())
    {
        return Err(std::io::Error::other(
            "Configure the provider and its API key name in system1-providers.json first.",
        ));
    }
    let vault = crate::execution::DeviceVault::new(data);
    match token {
        Some(value) if valid_api_key(value.expose_secret()) => vault.store(name, &value),
        Some(_) => {
            return Err(std::io::Error::other(
                "Supply one provider API token, without a session or OAuth credential.",
            ));
        }
        None => vault.remove(name),
    }
    .map_err(std::io::Error::other)
}

#[must_use]
pub fn available(data: &std::path::Path, config: &Config) -> bool {
    orbist_trace::skip!("Read-only availability poll of the provider chain");
    if !config.enabled {
        return false;
    }
    let vault = crate::execution::DeviceVault::new(data);
    bindings(data).iter().any(|binding| {
        config.chain.contains(&binding.target)
            && (binding.target != Target::CheapestSlotted
                || binding.slot.estimated_micros.is_some())
            && binding.valid()
            && binding.token(&vault).is_ok()
    })
}

pub struct Context {
    pub peer: PeerIdentity,
    pub source: crate::execution::Source,
    pub project: String,
    pub session: String,
    pub operation: String,
    pub policy_revision: u64,
    pub computer_revision: u64,
    pub project_revision: u64,
}

#[derive(Debug)]
pub struct Paid {
    pub turn: Option<String>,
    pub effect: String,
    pub model: String,
    pub slot: Slot,
    pub price_per_million: Option<u64>,
    pub attempt: Attempt,
}

struct Payload(Option<Scrubbed>);
impl Outbound for Payload {
    fn send(&mut self, _: Channel, _: &str, body: Scrubbed) {
        self.0 = Some(body);
    }
}

fn payload(
    binding: &Binding,
    question: &Question,
    scrubber: &Scrubber,
) -> Result<Scrubbed, Failure> {
    if let Question::Extract { blocks } = question
        && blocks.iter().any(|(_, text)| {
            !matches!(
                text.as_str(),
                "ok" | "passed" | "error" | "fatal" | "panic" | "warning" | "warn"
            )
        })
    {
        return Err(Failure::Denied);
    }
    let raw = json!(question);
    if scrubber.value(&raw).value() != &raw {
        return Err(Failure::Denied);
    }
    let fields = json!({"model":binding.model,"prompt":raw.to_string()});
    let mut settings = Settings::default();
    settings.enable(Channel::Provider, &binding.destination);
    let report = prepare(
        scrubber,
        &settings,
        Channel::Provider,
        fields.as_object().ok_or(Failure::Invalid)?,
    )
    .ok_or(Failure::Denied)?;
    let mut body = Payload(None);
    deliver(report, &settings, &mut body).map_err(|_| Failure::Revoked)?;
    body.0
        .filter(|b| b.value() == &fields)
        .ok_or(Failure::Denied)
}

impl Context {
    pub fn request(
        &self,
        binding: &Binding,
        question: &Question,
        scrubber: &Scrubber,
    ) -> Result<(String, Operation), Failure> {
        let body = payload(binding, question, scrubber)?;
        self.operation(binding, &body)
    }

    fn operation(
        &self,
        binding: &Binding,
        body: &Scrubbed,
    ) -> Result<(String, Operation), Failure> {
        orbist_trace::skip!(
            "Builds a provider request from scrubbed content; the payload is never traced"
        );
        if !binding.valid()
            || [&self.project, &self.session, &self.operation]
                .iter()
                .any(|s| s.trim().is_empty())
        {
            return Err(Failure::Denied);
        }
        let id = spec_digest(
            &json!((
                &self.peer,
                &self.project,
                &self.session,
                &self.operation,
                binding.target,
                spec_digest(&body.value().to_string())
            ))
            .to_string(),
        );
        let op = Operation {
            actor: self.peer.node_key.0.clone(),
            project: self.project.clone(),
            task: self.session.clone(),
            attempt: self.operation.clone(),
            step: json!(binding.target).to_string(),
            pin: self.peer.node_key.0.clone(),
            selection: binding.model.clone(),
            action: ACTION.into(),
            command_revision: binding.revision,
            inputs: [
                ("digest".into(), spec_digest(&body.value().to_string())),
                ("binding".into(), spec_digest(&json!(binding).to_string())),
            ]
            .into(),
            data_version: self.computer_revision.to_string(),
            scope: binding.slot.id.clone(),
            destination: binding.destination.clone(),
            policy_revision: self.policy_revision,
            config_revision: self.project_revision,
            secrets: [(spec_digest(&binding.key), binding.revision)].into(),
        };
        Ok((format!("system1/{id}"), op))
    }
}

pub struct Chain<'a, J, A> {
    pub journal: &'a mut J,
    pub home: &'a A,
    pub context: &'a Context,
    pub config: &'a Config,
    pub bindings: &'a [Binding],
    pub authorize: &'a dyn Fn(&Binding, &Operation) -> Result<(), Failure>,
    pub vault: &'a dyn Vault,
    pub scrubber: &'a Scrubber,
    pub transport: &'a mut dyn Transport,
    pub remaining_ms: &'a dyn Fn() -> u32,
    pub record: &'a mut dyn FnMut(Paid),
}

impl<J: Durable, A: Authority> Chain<'_, J, A> {
    pub fn extraction(
        &mut self,
        original: &orbist_system1::Output,
    ) -> Option<Vec<std::ops::Range<u32>>> {
        let config = self.config;
        if !config.compress
            || !config.extract
            || orbist_system1::compress(original, config.limits.output_bytes, None) == *original
        {
            return None;
        }
        let out = std::str::from_utf8(&original.stdout).ok()?;
        let err = std::str::from_utf8(&original.stderr).ok()?;
        let mut remaining = (config.limits.prompt_bytes as usize).checked_sub(
            serde_json::to_vec(&Question::Extract { blocks: vec![] })
                .ok()?
                .len(),
        )?;
        let blocks = out
            .lines()
            .chain(err.lines())
            .enumerate()
            .filter_map(|(i, line)| {
                let tag = crate::execution::spill::status(line)?;
                Some((u32::try_from(i).ok()?, tag.to_owned()))
            })
            .enumerate()
            .map_while(|(i, block)| {
                let size = serde_json::to_vec(&block).ok()?.len() + usize::from(i > 0);
                remaining = remaining.checked_sub(size)?;
                Some(block)
            })
            .collect();
        match self.run(&Question::Extract { blocks })? {
            Answer::Spans(spans) => Some(spans),
            _ => None,
        }
    }

    pub fn instructions(
        &mut self,
        bank: &orbist_system1::Bank,
        prompt: &str,
        prior: &str,
    ) -> String {
        let config = self.config;
        let mut matches = if config.skills {
            orbist_system1::select(bank, prompt, None, config.limits.prompt_bytes)
        } else {
            Vec::new()
        };
        if matches.len() > 1 {
            let ids = matches.iter().map(|s| s.id.clone()).collect();
            if let Some(Answer::Skills(selected)) = self.run(&Question::Skills {
                subject: "narrow relevant skills".into(),
                ids,
            }) {
                matches.retain(|s| selected.contains(&s.id));
            }
        }
        crate::execution::native::append_descriptions(config, prior, &matches)
    }

    pub fn run(&mut self, question: &Question) -> Option<Answer> {
        let config = self.config;
        match question {
            Question::Extract { .. } if !config.extract => return None,
            Question::Skills { .. } if !config.skills => return None,
            _ => {}
        }
        let remaining = self.remaining_ms;
        let sent = Cell::new(None);
        let mut receipts = Vec::new();
        let result = decide(
            config,
            &mut Round {
                chain: self,
                sent: &sent,
                attempted: Vec::new(),
                selected: None,
            },
            question,
            &mut || remaining(),
            &mut |attempt| {
                if let Some((effect, binding, turn)) = sent.take() {
                    receipts.push(Paid {
                        turn,
                        effect,
                        model: binding.model.clone(),
                        slot: binding.slot.clone(),
                        price_per_million: binding.price_per_million,
                        attempt,
                    });
                }
            },
        );
        let mut recorded = true;
        for receipt in receipts {
            recorded &= self.persist(&receipt).unwrap_or(false);
            (self.record)(receipt);
        }
        if !recorded {
            orbist_trace::event!("system1.receipt_failed", "session": self.context.session);
        }
        result.filter(|_| recorded)
    }

    fn persist(&mut self, paid: &Paid) -> Result<bool, ReplicaError> {
        use crate::execution::{self, System1Receipt};
        let context = self.context;
        let op = execution::Operation {
            machine: context.peer.node_key.0.clone(),
            account: paid.slot.id.clone(),
            project: context.project.clone(),
            session: context.session.clone(),
            operation: context.operation.clone(),
            source: context.source,
            timestamp: self.home.now().0,
            revision: context.project_revision,
        };
        let receipt = System1Receipt::Attempt {
            id: paid.effect.clone(),
            turn: paid.turn.clone(),
            provider: serde_json::to_value(paid.attempt.target)?
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            model: paid.model.clone(),
            outcome: paid.attempt.result.as_ref().map(|_| ()).map_err(|e| *e),
            spend: paid.attempt.usage,
            price_per_million: paid.price_per_million,
        };
        execution::record_system1(self.journal, &op, &receipt)
    }
}

impl<J: Durable, A: Authority> Judge for Chain<'_, J, A> {
    fn session(&self) -> Option<&str> {
        orbist_trace::skip!("The route and judgment events include this session");
        Some(&self.context.session)
    }

    fn legacy_worker_judgment(&self) -> bool {
        false
    }

    fn cache_scope(&self) -> Option<String> {
        let c = self.context;
        Some(spec_digest(
            &json!((
                ACTION,
                &c.peer,
                &c.project,
                c.policy_revision,
                c.project_revision,
                c.computer_revision,
                self.config,
                self.bindings
            ))
            .to_string(),
        ))
    }

    fn tiers_enabled(&self) -> bool {
        orbist_trace::skip!("Pure configuration flag read");
        self.config.enabled && self.config.tiers
    }

    fn choose(&mut self, subject: &str, choices: &[&str]) -> Option<String> {
        let q = Question::Choose {
            subject: subject.into(),
            ids: choices.iter().map(|s| (*s).to_owned()).collect(),
        };
        match self.run(&q)? {
            Answer::Choice(id) => Some(id),
            _ => None,
        }
    }
}

type Transmission<'a> = (String, &'a Binding, Option<String>);

struct Round<'a, 'b, J, A> {
    chain: &'a mut Chain<'b, J, A>,
    sent: &'a Cell<Option<Transmission<'b>>>,
    attempted: Vec<&'b Binding>,
    selected: Option<&'b Binding>,
}

fn refused(error: &Refused) -> Failure {
    match error {
        Refused::Unverifiable
        | Refused::Stale
        | Refused::Order(OrderError::Revoked | OrderError::Expired) => Failure::Revoked,
        _ => Failure::Denied,
    }
}

struct Ready<'a> {
    binding: &'a Binding,
    effect: String,
    operation: Operation,
    body: Scrubbed,
    key: SecretString,
}

impl<'b, J: Durable, A: Authority> Round<'_, 'b, J, A> {
    fn prepare(&self, binding: &'b Binding, q: &Question) -> Result<Ready<'b>, Failure> {
        orbist_trace::skip!(
            "Prepares a provider request with credentials and scrubbed payload; neither may be traced"
        );
        let chain = &self.chain;
        if (chain.remaining_ms)() == 0 {
            return Err(Failure::Exhausted);
        }
        let body = payload(binding, q, chain.scrubber)?;
        let (effect, operation) = chain.context.operation(binding, &body)?;
        let req = Request {
            effect: &effect,
            operation: &operation,
            peer: &chain.context.peer,
            now: chain.home.now().0,
        };
        check_disclosure(chain.journal, chain.home, &req, false).map_err(|e| refused(&e))?;
        (chain.authorize)(binding, &operation)?;
        let key = binding.token(chain.vault)?;
        if body.value().to_string().contains(key.expose_secret()) {
            return Err(Failure::Denied);
        }
        Ok(Ready {
            binding,
            effect,
            operation,
            body,
            key,
        })
    }

    fn select(&mut self, target: Target, q: &Question) -> Result<Ready<'b>, Failure> {
        let mut available = self.chain.bindings.iter().filter(|b| {
            b.target == target
                && !self
                    .attempted
                    .iter()
                    .any(|a| a.destination == b.destination && a.model == b.model)
        });
        if target != Target::CheapestSlotted {
            let binding = available.next().ok_or(Failure::Unavailable)?;
            self.selected = Some(binding);
            self.attempted.push(binding);
            return self.prepare(binding, q);
        }
        let mut candidates: Vec<_> = available.collect();
        let mut slots: Vec<_> = candidates.iter().map(|b| b.slot.clone()).collect();
        while let Some(slot) = cheapest(&slots) {
            let index = slots
                .iter()
                .position(|s| s == slot)
                .ok_or(Failure::Unavailable)?;
            slots.swap_remove(index);
            let binding = candidates.swap_remove(index);
            match self.prepare(binding, q) {
                Err(failure @ (Failure::Denied | Failure::MissingKey | Failure::Unavailable)) => {
                    orbist_trace::event!("system1.slot_skipped", "session": self.chain.context.session,
                        "provider": target, "model": binding.model, "slot": binding.slot.id, "failure": failure);
                }
                result => {
                    self.selected = Some(binding);
                    return result;
                }
            }
        }
        Err(Failure::Unavailable)
    }

    fn send(
        &mut self,
        target: Target,
        q: &Question,
        budget: u32,
        usage: &mut Spend,
    ) -> Result<Answer, Failure> {
        let Ready {
            binding: b,
            effect,
            operation,
            body,
            key,
        } = self.select(target, q)?;
        let chain = &mut *self.chain;
        let req = Request {
            effect: &effect,
            operation: &operation,
            peer: &chain.context.peer,
            now: chain.home.now().0,
        };
        (chain.authorize)(b, &operation)?;
        if (chain.remaining_ms)() == 0 {
            return Err(Failure::Exhausted);
        }
        let mut reply = Err(Failure::Denied);
        let status = perform(chain.journal, chain.home, &req, || {
            let ms = budget.min((chain.remaining_ms)());
            if ms == 0 {
                reply = Err(Failure::Exhausted);
            } else {
                reply = chain.transport.post(
                    &b.destination,
                    &key,
                    &body,
                    ms,
                    chain.config.limits.output_bytes,
                );
                let turn = reply
                    .as_ref()
                    .ok()
                    .and_then(|v| v["id"].as_str())
                    .filter(|id| {
                        !id.is_empty()
                            && id.len() <= 256
                            && id
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                            && !id.contains(key.expose_secret())
                            && chain.scrubber.text(id).value() == *id
                    })
                    .map(str::to_owned);
                self.sent.set(Some((effect.clone(), b, turn)));
            }
            "completed".into()
        });
        let result = reply.and_then(|value| decode(&value, usage));
        status.map_err(|e| refused(&e))?;
        check_disclosure(chain.journal, chain.home, &req, true).map_err(|_| Failure::Revoked)?;
        (chain.authorize)(b, &operation).map_err(|_| Failure::Revoked)?;
        result
    }
}

impl<J: Durable, A: Authority> Provider for Round<'_, '_, J, A> {
    fn attempt_context(&self) -> AttemptContext<'_> {
        orbist_trace::skip!("This supplies metadata for system1.attempt");
        AttemptContext {
            session: Some(&self.chain.context.session),
            model: self.selected.map(|b| b.model.as_str()),
            slot: self.selected.map(|b| b.slot.id.as_str()),
        }
    }

    fn ask(&mut self, target: Target, question: &Question, remaining_ms: u32) -> Attempt {
        orbist_trace::skip!("decide records the validated outcome and excludes the raw answer");
        self.selected = None;
        let mut usage = Spend::default();
        let result = self.send(target, question, remaining_ms, &mut usage);
        Attempt {
            target,
            result,
            usage,
        }
    }
}

pub struct TierPlan<'a> {
    pub mode: Mode,
    pub upstream: Route<'a>,
    pub pin: Option<&'a str>,
    pub subject: &'a str,
    pub complexity: Option<Tier>,
    pub family: Option<&'a str>,
    pub policy_revision: u64,
}

impl<'a> TierPlan<'a> {
    pub fn route(
        &self,
        journal: &mut impl Durable,
        small: &mut dyn Judge,
        candidates: &'a [Candidate],
        mut eligible: impl FnMut(Route<'a>) -> bool,
    ) -> Result<Option<Outcome<'a>>, ReplicaError> {
        let route = |model| Route {
            model,
            ..self.upstream
        };
        let mut executes = self.upstream;
        let mut comparison = None;
        if let Some(pin) = self.pin {
            executes = route(pin);
        } else if self.mode != Mode::Upstream && small.tiers_enabled() {
            let allowed: Vec<_> = candidates
                .iter()
                .filter(|c| eligible(route(&c.id)))
                .cloned()
                .collect();
            let narrowed = shortlist(&allowed, self.complexity, self.family);
            let ids: Vec<_> = narrowed.iter().map(|c| c.id.as_str()).collect();
            let subject =
                serde_json::to_string(&("tier", self.subject, self.complexity, self.family))?;
            let Some(id) = judge(journal, small, &subject, self.policy_revision, &ids)? else {
                orbist_trace::event!("model.route_blocked", "session": small.session(), "tier": self.complexity, "reason": "no_eligible_models");
                return Ok(None);
            };
            let Some(chosen) = candidates.iter().find(|c| c.id == id) else {
                return Ok(None);
            };
            let suggested = route(&chosen.id);
            if self.mode == Mode::Active {
                executes = suggested;
            } else if eligible(suggested) {
                comparison = Some(suggested);
            }
        }
        let candidate = candidates.iter().find(|c| c.id == executes.model);
        let allowed = candidate.is_some() && eligible(executes);
        orbist_trace::event!("model.route", "session": small.session(), "mode": format!("{:?}", self.mode),
            "pinned": self.pin.is_some(), "requested_tier": self.complexity,
            "tier": candidate.map(|c| c.tier), "model": executes.model, "slot": executes.account,
            "preview": comparison.map(|r| r.model), "allowed": allowed);
        Ok(allowed.then_some(Outcome {
            executes,
            comparison,
        }))
    }
}
