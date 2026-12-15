use std::fs;

use orbist_engine::{
    execution::{
        Channel, Outbound, PreviewStore, QueuedPreview, Scrubbed, Scrubber, Settings,
        authorize_debug, identify_debug_viewer, prepare, preview,
    },
    work::{self, Card, CardError, Target},
};
use orbist_protocol::PeerIdentity;
use serde_json::json;

use super::{Action, Record, Unsupported};
use crate::{Sim, world::FAILED};

const DIAGNOSTICS: &str = "diagnostics";
const SINK: &str = "sink";
const UPLOAD: Channel = Channel::Feedback;

#[derive(Clone)]
pub(crate) enum Intent {
    Seen(Card),
    Answer(Card, String),
}

#[derive(Default)]
pub(crate) struct State {
    cards_used: bool,
    queued: Vec<(String, Intent)>,
    sharing: Settings,
    approved: Option<String>,
    pending: Option<QueuedPreview>,
}

struct Previews;

impl PreviewStore for Previews {
    fn save(&mut self, _body: &Scrubbed) -> Option<u64> {
        Some(1)
    }
}

#[derive(Default)]
struct Sent(Vec<String>);

impl Outbound for Sent {
    fn send(&mut self, _channel: Channel, destination: &str, _body: Scrubbed) {
        self.0.push(destination.to_owned());
    }
}

fn card(id: &str, revision: &str) -> Result<Card, Unsupported> {
    Ok(Card {
        id: id.to_owned(),
        revision: revision.parse().map_err(|_| Unsupported("revision"))?,
    })
}

fn reference(text: &str) -> Result<Card, Unsupported> {
    let (id, revision) = text.split_once(':').ok_or(Unsupported("card"))?;
    card(id, revision)
}

fn shown(card: &Card) -> String {
    format!("{}:{}", card.id, card.revision)
}

impl Sim {
    pub(super) fn view(&mut self, device: &str, action: Action<'_>) -> Result<bool, Unsupported> {
        match action {
            Action::Publish(id, revision) if revision.parse::<u64>().is_ok() => {
                work::publish_card(&mut self.coordinator, &card(id, revision)?)
                    .map_err(|_| FAILED)?;
                return Ok(false);
            }
            Action::Seen(id, revision) => self.intend(device, Intent::Seen(card(id, revision)?))?,
            Action::Answer(shown, answer) if shown.contains(':') => {
                let intent = Intent::Answer(reference(shown)?, answer.to_owned());
                self.intend(device, intent)?;
            }
            Action::RaceAnswers(shown, first, second) if shown.contains(':') => {
                self.race_cards(&reference(shown)?, [first, second])?;
            }
            Action::Replay(shown) if self.queued_for(device, shown) => {
                self.deliver_queued(device)?;
            }
            Action::Restrict(viewer, reason @ "scope changed") => {
                let peer = self.claimed(viewer)?;
                work::withhold_cards(&mut self.coordinator, &peer, reason).map_err(|_| FAILED)?;
            }
            Action::Attach("dev session") => {
                let peer = self.claimed(device)?;
                if let Err(reason) = identify_debug_viewer(&self.coordinator, &peer) {
                    self.refused_at_home(reason);
                }
            }
            Action::Invoke("debug", _) => {
                let peer = self.claimed(device)?;
                if let Err(reason) = authorize_debug(&self.coordinator, &peer) {
                    self.refused_at_home(reason);
                }
            }
            Action::Approve(subject, "once") if subject.starts_with(DIAGNOSTICS) => {
                let peer = self.claimed(device)?;
                self.approve_share(peer, subject)?;
            }
            Action::Invoke(subject, "upload") if subject.starts_with(DIAGNOSTICS) => {
                let peer = self.claimed(device)?;
                self.upload(&peer, subject);
            }
            Action::Revoke(DIAGNOSTICS) => self.world.views.sharing.disable(UPLOAD),
            Action::Replay(DIAGNOSTICS) => {
                if let Some(approved) = self.world.views.approved.clone() {
                    let peer = self.claimed(device)?;
                    self.send_pending(&peer, &approved);
                }
            }
            Action::ConfirmReset(listed) if listed.contains(':') => self.confirm_reset(listed)?,
            Action::Replay("reset") => self.clean_up()?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn refused_at_home(&mut self, reason: &str) {
        let home = self.home.clone();
        self.world
            .refusals
            .entry(home)
            .or_default()
            .push(reason.to_owned());
    }

    fn intend(&mut self, device: &str, intent: Intent) -> Result<(), Unsupported> {
        self.world.views.cards_used = true;
        if self.world.connected(device, &self.home) {
            self.apply_intent(device, &intent)
        } else {
            self.world.views.queued.push((device.to_owned(), intent));
            Ok(())
        }
    }

    fn apply_intent(&mut self, device: &str, intent: &Intent) -> Result<(), Unsupported> {
        let peer = self.claimed(device)?;
        let outcome = match intent {
            Intent::Seen(card) => work::seen_card(&mut self.coordinator, &peer, card),
            Intent::Answer(card, answer) => self.answer_once(&peer, card, answer),
        };
        match outcome {
            Ok(()) => Ok(()),
            Err(CardError::Journal(_)) => Err(FAILED),
            Err(refusal) => {
                self.refused_at_home(&refusal.to_string());
                Ok(())
            }
        }
    }

    fn answer_once(
        &mut self,
        peer: &PeerIdentity,
        card: &Card,
        answer: &str,
    ) -> Result<(), CardError> {
        let before = work::card_decisions(&self.coordinator)?.len();
        let decided = work::answer_card(&mut self.coordinator, peer, card, answer)?;
        if work::card_decisions(&self.coordinator)?.len() > before {
            let home = self.home.clone();
            let effect = format!("{}:{}", shown(card), decided.answer);
            self.world.service.apply(&home, &effect);
        }
        Ok(())
    }

    fn race_cards(&mut self, card: &Card, offers: [&str; 2]) -> Result<(), Unsupported> {
        self.world.views.cards_used = true;
        let home = [self.home.as_str(), self.home.as_str()];
        let lost = self.world.service.crashed_at(home, "before commit");
        for offered in offers {
            let (device, answer) = offered.split_once(':').ok_or(Unsupported("answer"))?;
            let intent = Intent::Answer(card.clone(), answer.to_owned());
            if !lost {
                self.apply_intent(device, &intent)?;
            }
            self.world.views.queued.push((device.to_owned(), intent));
        }
        Ok(())
    }

    fn queued_for(&self, device: &str, wanted: &str) -> bool {
        self.world.views.queued.iter().any(|(from, intent)| {
            from == device && matches!(intent, Intent::Answer(card, _) if shown(card) == wanted)
        })
    }

    pub(crate) fn deliver_queued(&mut self, device: &str) -> Result<(), Unsupported> {
        let (due, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.world.views.queued)
            .into_iter()
            .partition(|(from, _)| from == device);
        self.world.views.queued = kept;
        for (_, intent) in due {
            self.apply_intent(device, &intent)?;
        }
        Ok(())
    }

    pub(crate) fn deliver_receipts(&mut self, device: &str) -> Result<(), Unsupported> {
        let seen =
            |(from, intent): &(String, Intent)| from == device && matches!(intent, Intent::Seen(_));
        let (due, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.world.views.queued)
            .into_iter()
            .partition(seen);
        self.world.views.queued = kept;
        for (_, intent) in due {
            self.apply_intent(device, &intent)?;
        }
        Ok(())
    }

    fn approve_share(&mut self, peer: PeerIdentity, subject: &str) -> Result<(), Unsupported> {
        let destination = subject.split_once(':').map_or(SINK, |(_, sink)| sink);
        self.world.views.sharing.enable(UPLOAD, destination);
        self.world.views.approved = Some(destination.to_owned());
        let fields = json!({ "message": subject });
        let scrubber = Scrubber::new([]).map_err(|_| FAILED)?;
        let report = fields
            .as_object()
            .and_then(|fields| prepare(&scrubber, &self.world.views.sharing, UPLOAD, fields))
            .ok_or(FAILED)?;
        let shown = preview(report, &mut Previews).map_err(|_| FAILED)?;
        let id = shown.id();
        self.world.views.pending = Some(
            shown
                .approve(&self.coordinator, peer, id)
                .map_err(|_| FAILED)?,
        );
        Ok(())
    }

    fn upload(&mut self, peer: &PeerIdentity, subject: &str) {
        let destination = subject.split_once(':').map_or(SINK, |(_, sink)| sink);
        if self.world.views.approved.as_deref() == Some(destination) {
            self.send_pending(peer, destination);
        } else {
            self.world
                .prompts
                .push(format!("{DIAGNOSTICS}:{destination}"));
        }
    }

    fn send_pending(&mut self, peer: &PeerIdentity, destination: &str) {
        if !self.world.connected(&self.home, destination) {
            return;
        }
        let Some(pending) = self.world.views.pending.take() else {
            return;
        };
        let mut sent = Sent::default();
        if pending
            .release(
                &self.coordinator,
                peer,
                &self.world.views.sharing,
                &mut sent,
            )
            .is_err()
        {
            self.refused_at_home("revoked");
            return;
        }
        for sink in sent.0 {
            self.world.service.apply(&sink, DIAGNOSTICS);
        }
    }

    fn confirm_reset(&mut self, listed: &str) -> Result<(), Unsupported> {
        let targets = listed
            .split('+')
            .map(|entry| {
                let (machine, file) = entry.split_once(':').ok_or(Unsupported("target"))?;
                Ok(Target {
                    machine: machine.to_owned(),
                    file: file.to_owned(),
                })
            })
            .collect::<Result<Vec<_>, Unsupported>>()?;
        work::confirm_cleanup(&mut self.coordinator, &targets).map_err(|_| FAILED)?;
        self.clean_up()
    }

    fn clean_up(&mut self) -> Result<(), Unsupported> {
        for target in work::pending_cleanup(&self.coordinator).map_err(|_| FAILED)? {
            let label = format!("{}:{}", target.machine, target.file);
            self.world.held_claims.retain(|held| *held != label);
            if !self.world.connected(&target.machine, &self.home)
                || !self.world.running(&target.machine)
            {
                self.world.held_claims.push(label);
                continue;
            }
            if let Some(worktree) = self.world.devices.worktree(&target.machine) {
                fs::remove_file(worktree.join(&target.file)).map_err(|_| FAILED)?;
            }
            let effect = format!("remove:{}", target.file);
            self.world.service.apply(&target.machine, &effect);
            work::settle_cleanup(&mut self.coordinator, &target).map_err(|_| FAILED)?;
        }
        Ok(())
    }

    pub(super) fn viewer_record(
        &self,
        device: &str,
        record: Record<'_>,
    ) -> Option<Result<Vec<String>, Unsupported>> {
        if !self.world.views.cards_used {
            return None;
        }
        let viewer = |name: &str| self.world.peers.get(name).ok_or(FAILED);
        let listed = |cards: Vec<Card>| cards.iter().map(shown).collect();
        match record {
            Record::Receipts(name) => Some(viewer(name).and_then(|peer| {
                work::seen_cards(&self.coordinator, peer)
                    .map(listed)
                    .map_err(|_| FAILED)
            })),
            Record::Unread => Some(viewer(device).and_then(|peer| {
                work::unread_cards(&self.coordinator, peer)
                    .map(listed)
                    .map_err(|_| FAILED)
            })),
            Record::Decisions => Some(
                work::card_decisions(&self.coordinator)
                    .map(|decisions| {
                        decisions
                            .iter()
                            .map(|known| format!("{}:{}", shown(&known.card), known.answer))
                            .collect()
                    })
                    .map_err(|_| FAILED),
            ),
            _ => None,
        }
    }
}
