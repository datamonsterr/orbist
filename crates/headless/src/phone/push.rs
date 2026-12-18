use std::{
    collections::{BTreeSet, HashMap},
    time::{Duration, Instant},
};

use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    rand::{SecureRandom as _, SystemRandom},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use orbist_protocol::{
    CardKind, CardView, LocalView, PhoneView, PushEnvironment, PushKind, PushPayload,
    PushRegistration, PushService, RelayPost, WithdrawnCard,
};
use tokio::sync::{mpsc, watch};

use super::{Job, Phone, Posting, channels::card_id, listen};

const HELD: Duration = Duration::from_secs(60);
const TITLE: usize = 200;
const TEXT: usize = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RelayPath {
    Push,
    Withdraw,
}

pub(crate) trait Relay: Send + Sync {
    fn post(&self, path: RelayPath, post: &RelayPost) -> u16;
}

fn key_bytes(key: &str) -> Option<[u8; 32]> {
    URL_SAFE_NO_PAD.decode(key).ok()?.try_into().ok()
}

pub(crate) fn check(registration: &PushRegistration) -> Result<(), &'static str> {
    let token = registration.token.as_str();
    let valid = match registration.service {
        PushService::Apns => {
            (1..=200).contains(&token.len())
                && token
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        }
        PushService::Fcm => {
            registration.environment == PushEnvironment::Production
                && (64..=512).contains(&token.len())
                && token
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_:-".contains(&byte))
        }
    };
    if !valid {
        return Err("the push address is not one this service gives");
    }
    let grant = registration.grant.split_once('.');
    if registration.grant.len() > 512
        || !grant.is_some_and(|(expiry, signature)| {
            !signature.is_empty() && expiry.parse::<u64>().is_ok()
        })
    {
        return Err("the relay grant is not an expiry and a signature");
    }
    key_bytes(&registration.key)
        .map(|_| ())
        .ok_or("the sealing key is not 32 bytes of base64url")
}

fn cipher(key: &[u8; 32]) -> Option<LessSafeKey> {
    UnboundKey::new(&AES_256_GCM, key)
        .ok()
        .map(LessSafeKey::new)
}

pub(crate) fn seal(key: &str, nonce: [u8; NONCE_LEN], payload: &PushPayload) -> Option<String> {
    let cipher = cipher(&key_bytes(key)?)?;
    let mut text = serde_json::to_vec(payload).ok()?;
    cipher
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut text)
        .ok()?;
    let mut sealed = nonce.to_vec();
    sealed.append(&mut text);
    Some(URL_SAFE_NO_PAD.encode(sealed))
}

#[cfg(test)]
pub(crate) fn open(key: &str, sealed: &str) -> Option<PushPayload> {
    let cipher = cipher(&key_bytes(key)?)?;
    let mut bytes = URL_SAFE_NO_PAD.decode(sealed).ok()?;
    let (nonce, bytes) = bytes.split_at_mut_checked(NONCE_LEN)?;
    let nonce = nonce.try_into().ok()?;
    let text = cipher
        .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::empty(), bytes)
        .ok()?;
    serde_json::from_slice(text).ok()
}

fn random<const N: usize>() -> Option<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).ok()?;
    Some(bytes)
}

fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let kept: String = text.chars().take(limit - 1).collect();
    let whole = kept
        .rsplit_once(' ')
        .map_or(kept.as_str(), |(head, _)| head);
    format!("{whole}…")
}

fn title(card: &CardView, view: &PhoneView) -> String {
    orbist_trace::skip!("Read-only notification title without card contents");
    let ask = match card.kind {
        CardKind::Question => "Decision",
        CardKind::Approval => "Approval",
        CardKind::Attention => "Attention",
        CardKind::Consent => "Consent",
        CardKind::Merge => "Merge",
        CardKind::Outcome
        | CardKind::Evidence
        | CardKind::WhatsNew
        | CardKind::Drift
        | CardKind::Unknown => "Note",
    };
    let project = view
        .tasks
        .iter()
        .find(|task| task.task == card.task)
        .and_then(|task| view.projects.iter().find(|held| held.id == task.project));
    let title = project.map_or_else(
        || ask.to_owned(),
        |project| format!("{ask} · {}", project.name),
    );
    cut(&title, TITLE)
}

pub(crate) struct Outgoing {
    pub pin: String,
    grant: String,
    node: Option<String>,
    pub path: RelayPath,
    pub registration: PushRegistration,
    pub post: RelayPost,
}

#[derive(Default)]
pub(crate) struct Notifier {
    known: Option<BTreeSet<String>>,
    sent: HashMap<String, HashMap<String, Vec<String>>>,
    held: HashMap<String, Instant>,
    all_held: Option<Instant>,
}

impl Notifier {
    fn open(&self, pin: &str, now: Instant) -> bool {
        self.all_held.is_none_or(|until| until <= now)
            && self.held.get(pin).is_none_or(|until| *until <= now)
    }

    fn outgoing(
        phone: &Phone,
        registration: &PushRegistration,
        path: RelayPath,
        payload: &PushPayload,
    ) -> Option<Outgoing> {
        orbist_trace::skip!(
            "Builds a push message from notification text that must stay out of the trace"
        );
        Some(Outgoing {
            pin: phone.pin.clone(),
            grant: phone.grant.clone(),
            node: phone.node.clone(),
            path,
            registration: registration.clone(),
            post: RelayPost {
                service: registration.service,
                token: registration.token.clone(),
                environment: registration.environment,
                grant: registration.grant.clone(),
                sealed: seal(&registration.key, random()?, payload)?,
            },
        })
    }

    pub(crate) fn observe(
        &mut self,
        phones: &[Phone],
        view: &PhoneView,
        now: Instant,
    ) -> Vec<Outgoing> {
        let cards: BTreeSet<String> = view.cards.iter().map(card_id).collect();
        let Some(known) = self.known.replace(cards.clone()) else {
            return Vec::new();
        };
        let fresh: Vec<&CardView> = view
            .cards
            .iter()
            .filter(|card| !known.contains(&card_id(card)))
            .collect();
        let mut outgoing = Vec::new();
        for phone in phones {
            let Some(registration) = &phone.push else {
                self.sent.remove(&phone.pin);
                continue;
            };
            let open = self.open(&phone.pin, now);
            let sent = self.sent.entry(phone.pin.clone()).or_default();
            let gone: Vec<WithdrawnCard> = sent
                .keys()
                .filter(|card| !cards.contains(*card))
                .map(|card| WithdrawnCard {
                    card: card.clone(),
                    pushes: sent[card].clone(),
                })
                .collect();
            if open && registration.withdrawals && !gone.is_empty() {
                for withdrawn in &gone {
                    sent.remove(&withdrawn.card);
                }
                let payload = PushPayload::Withdraw {
                    kind: PushKind::Withdraw,
                    v: 1,
                    cards: gone,
                };
                outgoing.extend(Self::outgoing(
                    phone,
                    registration,
                    RelayPath::Withdraw,
                    &payload,
                ));
            }
            if !open {
                continue;
            }
            for card in &fresh {
                let Some(push) = random::<12>().map(|bytes| URL_SAFE_NO_PAD.encode(bytes)) else {
                    continue;
                };
                let payload = PushPayload::Card {
                    v: 1,
                    kind: PushKind::Card,
                    card: card_id(card),
                    title: title(card, view),
                    text: cut(&card.lead, TEXT),
                    push: push.clone(),
                };
                if let Some(post) = Self::outgoing(phone, registration, RelayPath::Push, &payload) {
                    sent.entry(card_id(card)).or_default().push(push);
                    outgoing.push(post);
                }
            }
        }
        outgoing
    }

    pub(crate) fn answered(&mut self, pin: &str, status: u16, now: Instant) -> bool {
        orbist_trace::skip!("Push payloads are private; delivery records outcomes");
        match status {
            429 => {
                self.held.insert(pin.to_owned(), now + HELD);
            }
            503 => self.all_held = Some(now + HELD),
            410 | 403 => {
                self.sent.remove(pin);
                return true;
            }
            200..=299 => {}
            other => orbist_trace::err!("phone: the push relay answered {other}"),
        }
        false
    }
}

async fn forget(jobs: &mpsc::Sender<Job>, pin: String, refused: PushRegistration) {
    orbist_trace::skip!("Push tokens are private; the caller records removal");
    let outcome = listen::ask(jobs, move |home, _| {
        let Ok(Some(mut phone)) = super::phone(home, &pin) else {
            return Ok(());
        };
        if phone.push.as_ref() != Some(&refused) {
            return Ok(());
        }
        phone.push = None;
        super::save(home, &phone)
    })
    .await;
    if let Ok(Err(error)) = outcome {
        orbist_trace::err!("phone: {error}");
    }
}

pub(crate) async fn notify(
    jobs: mpsc::Sender<Job>,
    mut views: watch::Receiver<LocalView>,
    relay: Posting,
) {
    orbist_trace::skip!("Delivers push content that can hold user text, so it is not recorded");
    let mut notifier = Notifier::default();
    loop {
        let Ok((phones, view)) = listen::current(&jobs).await else {
            return;
        };
        for outgoing in notifier.observe(&phones, &view, Instant::now()) {
            let relay = relay.clone();
            let Outgoing {
                pin,
                grant,
                node,
                path,
                registration,
                post,
            } = outgoing;
            let jobs_for_check = jobs.clone();
            let recipient = pin.clone();
            let expected = registration.clone();
            let Ok(Ok(status)) = tokio::task::spawn_blocking(move || {
                let check = listen::ask(&jobs_for_check, move |home, service| {
                    if !service.may_publish(home) {
                        return Err(orbist_protocol::Refusal::StaleGeneration);
                    }
                    let mode = service.network_mode();
                    if !mode.allows_orbist_service() {
                        orbist_trace::event!(
                            "network.blocked",
                            "surface": "push",
                            "mode": format!("{mode:?}").to_lowercase()
                        );
                        return Err(orbist_protocol::Refusal::Revoked);
                    }
                    listen::authorized(home, &recipient, node.as_deref(), Some(&grant))
                        .filter(|phone| phone.push.as_ref() == Some(&expected))
                        .ok_or(orbist_protocol::Refusal::Revoked)
                        .map(drop)
                });
                tokio::runtime::Handle::current()
                    .block_on(check)
                    .map_err(|_| orbist_protocol::Refusal::Revoked)??;
                Ok::<_, orbist_protocol::Refusal>(relay.post(path, &post))
            })
            .await
            else {
                continue;
            };
            if notifier.answered(&pin, status, Instant::now()) {
                forget(&jobs, pin, registration).await;
            }
        }
        tokio::select! {
            changed = views.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            () = jobs.closed() => return,
        }
    }
}
