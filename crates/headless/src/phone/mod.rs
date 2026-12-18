mod channels;
pub(crate) mod diagnostics;
#[cfg(test)]
mod fixtures;
mod listen;
mod nearby;
pub(crate) mod push;
mod relay;
#[cfg(test)]
mod tests;
mod tls;

use std::{
    fs, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use aws_lc_rs::rand::{SecureRandom as _, SystemRandom};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{
    Capture, Command, LocalReply, LocalRequest, LocalView, PhoneMove, PhoneProject, PhoneRefusal,
    PhoneReply, PhoneRequest, PhoneSystem, PhoneTask, PhoneView, Photo, PushRegistration,
    RequestId, Role,
};
use orbist_store::{Change, Record, Scope};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

pub(crate) use listen::Whois;
pub(crate) use relay::{Hosted, relay_url};

use crate::{
    service::{Service, cloud::Caller},
    view,
};

pub(crate) type Job = Box<dyn FnOnce(&mut Coordinator, &mut Service) + Send>;

const DEVICES: &str = "phone/device/";
const INVITES: &str = "phone/invite/";
const INVITE_LIFETIME: u64 = 600_000;
const PHOTOS: usize = 8;
const PHOTO_BYTES: usize = 4 << 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Phone {
    pub pin: String,
    #[serde(default)]
    pub grant: String,
    pub name: String,
    pub system: PhoneSystem,
    pub node: Option<String>,
    pub push: Option<PushRegistration>,
    #[serde(default)]
    pub approve_identity: bool,
}

#[derive(Serialize, Deserialize)]
struct Invite {
    expires: u64,
}

pub(crate) struct Door {
    pub address: SocketAddr,
    pub advertised: Vec<SocketAddr>,
    pub pin: String,
    pub announce: bool,
    pub announced: Option<nearby::Announcement>,
}

impl Door {
    pub(crate) fn sync_network(&mut self, allows_network: bool) {
        if !self.announce {
            orbist_trace::skip!("Nearby discovery announcement is disabled on this gate");
            return;
        }
        if allows_network {
            if self.announced.is_none() {
                orbist_trace::event!("phone.discovery", "enabled": true);
                self.announced = nearby::Announcement::new(self)
                    .map_err(|error| orbist_trace::err!("phone: cannot announce nearby: {error}"))
                    .ok();
            } else {
                orbist_trace::skip!("Nearby announcement is already active");
            }
        } else if self.announced.take().is_some() {
            orbist_trace::event!("network.blocked", "surface": "discovery", "mode": "offline");
        } else {
            orbist_trace::skip!("Nearby announcement is already stopped");
        }
    }
}

const PORT: u16 = 47_624;

pub(crate) struct Gate {
    pub listen: Option<SocketAddr>,
    pub tailnet: IpAddr,
    pub whois: Whois,
    pub relay: Option<Posting>,
    pub announce: bool,
    pub network: crate::service::cloud::NetworkGate,
}

const VIRTUAL: [&str; 4] = ["docker", "br-", "veth", "virbr"];

pub(crate) fn interfaces() -> Vec<(String, IpAddr)> {
    orbist_trace::skip!("Pure network interface listing");
    let found = if_addrs::get_if_addrs().unwrap_or_else(|error| {
        orbist_trace::err!("phone: cannot list this computer's addresses: {error}");
        Vec::new()
    });
    found
        .into_iter()
        .map(|interface| {
            let ip = interface.ip();
            (interface.name, ip)
        })
        .collect()
}

pub(crate) fn advertised(
    bound: SocketAddr,
    tailnet: IpAddr,
    interfaces: Vec<(String, IpAddr)>,
) -> Vec<SocketAddr> {
    if !bound.ip().is_unspecified() {
        return vec![bound];
    }
    let lan = interfaces
        .into_iter()
        .filter(|(name, _)| !VIRTUAL.iter().any(|prefix| name.starts_with(prefix)))
        .map(|(_, ip)| ip)
        .filter(|ip| matches!(ip, IpAddr::V4(v4) if !v4.is_link_local()));
    let mut found: Vec<SocketAddr> = Vec::new();
    for ip in std::iter::once(tailnet).chain(lan) {
        let address = SocketAddr::new(ip, bound.port());
        if !ip.is_loopback() && !ip.is_unspecified() && !found.contains(&address) {
            found.push(address);
        }
    }
    found
}

impl Gate {
    pub(crate) async fn open(
        &self,
        directory: &Path,
        service: &mut Service,
    ) -> io::Result<mpsc::Receiver<Job>> {
        let listen = self
            .listen
            .unwrap_or_else(|| SocketAddr::from((Ipv4Addr::UNSPECIFIED, PORT)));
        let started = listen::start(
            directory,
            listen,
            service.views(),
            Arc::clone(&self.whois),
            self.relay.clone(),
        )
        .await?;
        let mut door = Door {
            advertised: advertised(started.address, self.tailnet, interfaces()),
            address: started.address,
            pin: started.pin,
            announce: self.announce,
            announced: None,
        };
        if self.announce {
            if self.network.allows_network() {
                door.announced = nearby::Announcement::new(&door)
                    .map_err(|error| orbist_trace::err!("phone: cannot announce nearby: {error}"))
                    .ok();
            } else {
                orbist_trace::event!(
                    "network.blocked",
                    "surface": "discovery",
                    "mode": "offline"
                );
            }
        }
        orbist_trace::out!("phones {}", door.address);
        service.open_door(door);
        Ok(started.jobs)
    }

    pub(crate) async fn open_on_request(
        &self,
        directory: &Path,
        service: &mut Service,
        request: &LocalRequest,
    ) -> Option<mpsc::Receiver<Job>> {
        orbist_trace::skip!("Pairing state changes are traced by the request handler");
        if *request != LocalRequest::InvitePhone {
            return None;
        }
        let opened = self.open(directory, service).await;
        opened
            .map_err(|error| orbist_trace::err!("phone: cannot listen: {error}"))
            .ok()
    }
}

pub(crate) fn wanted(home: &Coordinator) -> bool {
    phones(home).is_ok_and(|phones| !phones.is_empty())
}

pub(crate) fn now() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

fn hashed(text: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(text.as_bytes()))
}

pub(super) fn pairing_id(pin: &str, grant: &str) -> String {
    orbist_trace::skip!("Pure domain-separated digest for welcome.orbistPairingId");
    let mut hasher = Sha256::new();
    hasher.update(b"orbist-pairing-v1\0");
    hasher.update(pin.as_bytes());
    hasher.update(b"\0");
    hasher.update(grant.as_bytes());
    URL_SAFE_NO_PAD.encode(hasher.finalize())
}

fn put(key: String, value: &impl Serialize) -> Result<Change, String> {
    Ok(Change::Put(Record {
        scope: Scope::Engine,
        key,
        updated_at: now(),
        value: serde_json::to_value(value).map_err(|error| error.to_string())?,
    }))
}

fn drop_key(key: String) -> Change {
    Change::Delete {
        scope: Scope::Engine,
        key,
    }
}

pub(crate) fn commit(home: &mut Coordinator, changes: &[Change]) -> Result<(), String> {
    home.commit_with(None, changes)
        .map_err(|refusal| format!("the change could not be saved: {refusal:?}"))
}

fn held<T: serde::de::DeserializeOwned>(
    home: &Coordinator,
    key: &str,
) -> Result<Option<T>, ReplicaError> {
    orbist_trace::skip!("held is a storage helper and its caller records the resulting transition");
    let found = home.lookup(Scope::Engine, key)?;
    Ok(found
        .map(|record| serde_json::from_value(record.value))
        .transpose()?)
}

pub(crate) fn phones(home: &Coordinator) -> Result<Vec<Phone>, ReplicaError> {
    home.records(Scope::Engine)?
        .into_iter()
        .filter(|record| record.key.starts_with(DEVICES))
        .map(|record| Ok(serde_json::from_value(record.value)?))
        .collect()
}

fn phone(home: &Coordinator, pin: &str) -> Result<Option<Phone>, ReplicaError> {
    held(home, &format!("{DEVICES}{pin}"))
}

fn save(home: &mut Coordinator, phone: &Phone) -> Result<(), String> {
    let change = put(format!("{DEVICES}{}", phone.pin), phone)?;
    commit(home, &[change])
}

pub(crate) fn invite(home: &mut Coordinator, door: &Door) -> Result<(String, u64), String> {
    if door.advertised.is_empty() {
        return Err("this computer has no address a phone can reach".to_owned());
    }
    let mut code = [0; 32];
    SystemRandom::new()
        .fill(&mut code)
        .map_err(|_| "no random numbers".to_owned())?;
    let code = URL_SAFE_NO_PAD.encode(code);
    let expires = now().saturating_add(INVITE_LIFETIME);
    let change = put(format!("{INVITES}{}", hashed(&code)), &Invite { expires })?;
    commit(home, &[change])?;
    let link = orbist_mobile::join_link(&door.advertised, &door.pin, &code);
    Ok((link, expires))
}

pub(crate) fn revoke_invites(home: &mut Coordinator) -> Result<(), String> {
    let records = home
        .records(Scope::Engine)
        .map_err(|error| error.to_string())?;
    let changes: Vec<Change> = records
        .into_iter()
        .filter(|record| record.key.starts_with(INVITES))
        .map(|record| drop_key(record.key))
        .collect();
    commit(home, &changes)
}

pub(crate) fn remove(home: &mut Coordinator, pin: &str) -> Result<(), String> {
    orbist_trace::skip!(
        "remove is a storage helper and its caller records the resulting transition"
    );
    home.replace_phone(pin, &[drop_key(format!("{DEVICES}{pin}"))])
        .map_err(|error| error.to_string())
}

pub(crate) fn set_approver(home: &mut Coordinator, pin: &str, enabled: bool) -> Result<(), String> {
    orbist_trace::event!("phone.set_approver", "enabled": enabled);
    let mut known = phone(home, pin)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "unknown phone".to_owned())?;
    known.approve_identity = enabled;
    save(home, &known)
}

fn refusal(code: PhoneRefusal, reason: &(impl ToString + ?Sized)) -> PhoneReply {
    PhoneReply::Refused {
        code,
        reason: reason.to_string(),
    }
}

fn request_refused(reason: &(impl ToString + ?Sized)) -> PhoneReply {
    refusal(PhoneRefusal::Request, reason)
}

fn join(
    home: &mut Coordinator,
    code: &str,
    joined: &Phone,
    again: bool,
) -> Result<(), &'static str> {
    orbist_trace::skip!("Phone join exchange carrying pairing secrets, so it is not recorded");
    let key = format!("{INVITES}{}", hashed(code));
    let invite = held::<Invite>(home, &key)
        .map_err(|_| "unavailable")?
        .ok_or("unknown")?;
    if invite.expires <= now() {
        return Err("expired");
    }
    if !again
        && phone(home, &joined.pin)
            .map_err(|_| "unavailable")?
            .is_some()
    {
        return Err("paired");
    }
    let device = put(format!("{DEVICES}{}", joined.pin), joined).map_err(|_| "unavailable")?;
    home.replace_phone(&joined.pin, &[drop_key(key), device])
        .map_err(|_| "unavailable")
}

pub(crate) fn view_of(
    home: &mut Coordinator,
    project: Option<&str>,
) -> Result<PhoneView, ReplicaError> {
    let moves = moves(home)?;
    Ok(narrowed(view::read(home)?, moves, project))
}

fn moves(home: &Coordinator) -> Result<Vec<PhoneMove>, ReplicaError> {
    orbist_trace::skip!("Read-only projection of persisted move records");
    let word = |value: serde_json::Value| value.as_str().map(ToOwned::to_owned);
    home.home_moves()?
        .into_iter()
        .map(|held| {
            Ok(PhoneMove {
                source: held.source,
                target: held.target,
                step: word(serde_json::to_value(held.step)?).unwrap_or_default(),
                receiver: word(serde_json::to_value(held.receiver)?),
                status: word(serde_json::to_value(held.status)?).unwrap_or_default(),
            })
        })
        .collect()
}

fn narrowed(view: LocalView, moves: Vec<PhoneMove>, project: Option<&str>) -> PhoneView {
    orbist_trace::skip!("Pure read-only projection of LocalView for a phone client");
    let mates: Vec<_> = view
        .mates
        .into_iter()
        .filter(|mate| project.is_none_or(|wanted| mate.id == wanted))
        .collect();
    let tasks: Vec<PhoneTask> = mates
        .iter()
        .flat_map(|mate| {
            mate.crew.iter().map(|crew| PhoneTask {
                task: crew.task.clone(),
                project: mate.id.clone(),
                started: view
                    .runs
                    .iter()
                    .find(|run| run.task == crew.task)
                    .map_or(0, |run| run.started.saturating_mul(1000)),
                title: crew.title.clone(),
                status: crew.status,
                note: crew.note.clone(),
            })
        })
        .collect();
    let shown = |task: &str| project.is_none() || tasks.iter().any(|held| held.task == task);
    let cards = view
        .cards
        .into_iter()
        .filter(|card| shown(&card.task))
        .collect();
    let activity = view
        .turns
        .into_iter()
        .filter(|turn| shown(&turn.task))
        .collect();
    let pinned_notes = view
        .pinned_notes
        .into_iter()
        .filter(|note| project.is_none_or(|wanted| note.mate == wanted))
        .collect();
    PhoneView {
        projects: mates
            .into_iter()
            .map(|mate| PhoneProject {
                id: mate.id,
                name: mate.name,
                target: mate.target,
            })
            .collect(),
        cards,
        tasks,
        activity,
        moves,
        pinned_notes,
    }
}

fn pictures(directory: &Path, photos: &[Photo]) -> Result<Vec<String>, String> {
    if photos.len() > PHOTOS {
        return Err(format!("a message holds at most {PHOTOS} photos"));
    }
    let folder =
        std::path::absolute(directory.join("phone/photos")).map_err(|error| error.to_string())?;
    let validated = photos
        .iter()
        .map(|photo| {
            let bytes = STANDARD
                .decode(&photo.data)
                .map_err(|_| "a photo is not base64".to_owned())?;
            let kind = match bytes.as_slice() {
                [0xff, 0xd8, 0xff, ..] => "jpg",
                [0x89, b'P', b'N', b'G', ..] => "png",
                _ => return Err("a photo is not a JPEG or a PNG".to_owned()),
            };
            if bytes.len() > PHOTO_BYTES {
                return Err("a photo is too large".to_owned());
            }
            let name = URL_SAFE_NO_PAD.encode(Sha256::digest(&bytes));
            let path = folder.join(format!("{name}.{kind}"));
            Ok((path, bytes))
        })
        .collect::<Result<Vec<_>, String>>()?;
    fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    validated
        .into_iter()
        .map(|(path, bytes)| {
            write_photo(&path, &bytes).map_err(|error| error.to_string())?;
            Ok(path.display().to_string())
        })
        .collect()
}

fn write_photo(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let next = path.with_extension("next");
    fs::write(&next, bytes)?;
    fs::rename(next, path)
}

#[deny(
    clippy::wildcard_enum_match_arm,
    clippy::match_wildcard_for_single_variants
)]
fn write_of(
    directory: &Path,
    scope: &str,
    request: PhoneRequest,
) -> Result<(String, LocalRequest), PhoneReply> {
    orbist_trace::skip!("serve traces validated writes through service.request");
    Ok(match request {
        PhoneRequest::Answer {
            key,
            task,
            question,
            answer,
        } => (
            key,
            LocalRequest::Answer {
                task,
                question,
                answer,
            },
        ),
        PhoneRequest::Decide {
            key,
            card,
            update,
            answer,
        } => (
            key,
            LocalRequest::Decide {
                card,
                update,
                answer,
            },
        ),
        PhoneRequest::Message {
            key,
            target,
            mut text,
            photos,
        } => {
            let paths = pictures(directory, &photos).map_err(|error| request_refused(&error))?;
            if !paths.is_empty() {
                text = format!("{text}\n\nPhotos from the phone:\n{}", paths.join("\n"));
            }
            let command = Command::Ask {
                request: RequestId(format!("phone-{scope}-{key}")),
                target,
                capture: Capture::Typed(text),
            };
            (key, LocalRequest::Submit(command))
        }
        PhoneRequest::Steer { key, task, message } => (key, LocalRequest::Steer { task, message }),
        PhoneRequest::Stop { key, task } => (key, LocalRequest::Stop { task }),
        PhoneRequest::Continue { key, task } => (key, LocalRequest::Retry { task }),
        PhoneRequest::View { .. }
        | PhoneRequest::Push { .. }
        | PhoneRequest::Diagnostic { .. }
        | PhoneRequest::Leave => {
            return Err(request_refused("not a change a phone makes"));
        }
    })
}

pub(crate) fn serve(
    home: &mut Coordinator,
    service: &mut Service,
    pin: &str,
    request: PhoneRequest,
) -> PhoneReply {
    if !service.may_publish(home) {
        orbist_trace::event!("phone.reply_fenced");
        let redirect = home.redirect();
        if !redirect.is_empty() {
            return request_refused(&orbist_fleet::SessionError::NotLeader { leader: redirect });
        }
        return request_refused(&orbist_protocol::Refusal::StaleGeneration);
    }
    let mut known = match phone(home, pin) {
        Ok(Some(known)) => known,
        Ok(None) => return refusal(PhoneRefusal::Unpaired, "this phone was removed"),
        Err(error) => return request_refused(&error),
    };
    let answer = match request {
        PhoneRequest::View { project } => {
            orbist_trace::skip!("Phone view polls are read-only");
            view_of(home, project.as_deref()).map_or_else(
                |error| request_refused(&error),
                |view| PhoneReply::View(Box::new(view)),
            )
        }
        PhoneRequest::Push { registration } => {
            let kept = registration.is_some();
            if let Some(registration) = &registration
                && let Err(reason) = push::check(registration)
            {
                orbist_trace::event!("phone.push", "kept": false, "success": false);
                return request_refused(reason);
            }
            known.push = registration;
            let saved = save(home, &known);
            orbist_trace::event!("phone.push", "kept": kept && saved.is_ok(), "success": saved.is_ok());
            saved.map_or_else(
                |error| request_refused(&error),
                |()| PhoneReply::PushKept { kept },
            )
        }
        PhoneRequest::Diagnostic { event } => {
            if let Err(reason) = diagnostics::validate(&event) {
                orbist_trace::event!("phone.diagnostic_refused", "reason": reason);
                return request_refused(reason);
            }
            diagnostics::accept(home, &known, event)
                .map_or_else(|error| request_refused(&error), |_| PhoneReply::Done)
        }
        PhoneRequest::Leave => {
            let removed = remove(home, pin);
            orbist_trace::event!("phone.leave", "success": removed.is_ok());
            removed.map_or_else(|error| request_refused(&error), |()| PhoneReply::Done)
        }
        request @ (PhoneRequest::Answer { .. }
        | PhoneRequest::Decide { .. }
        | PhoneRequest::Message { .. }
        | PhoneRequest::Steer { .. }
        | PhoneRequest::Stop { .. }
        | PhoneRequest::Continue { .. }) => {
            let scope = pairing_id(pin, &known.grant);
            let (key, request) = match write_of(service.directory(), &scope, request) {
                Ok(write) => write,
                Err(refused) => {
                    orbist_trace::event!("phone.write_refused", "stage": "prepare");
                    return refused;
                }
            };
            if key.is_empty() || key.len() > 128 {
                orbist_trace::event!("phone.write_refused", "stage": "key");
                return request_refused("a change needs a key of 1 to 128 characters");
            }
            let caller = Caller::remote(pin, Role::Phone);
            let op = crate::service::trace::begin(&caller, &request);
            let reply = service.once(home, &format!("phone-{scope}-{key}"), request, Some(&known));
            service.advance(home);
            crate::service::trace::finish(op, Some(&reply));
            match reply {
                LocalReply::Done => PhoneReply::Done,
                LocalReply::Accepted { task } => PhoneReply::Accepted { task },
                LocalReply::Refused { reason } => request_refused(&reason),
                _ => request_refused("the service did not answer"),
            }
        }
    };
    if service.may_publish(home) {
        answer
    } else {
        request_refused(&orbist_protocol::Refusal::StaleGeneration)
    }
}

pub(crate) type Posting = Arc<dyn push::Relay>;

pub(crate) async fn next(jobs: &mut Option<mpsc::Receiver<Job>>) -> Option<Job> {
    match jobs {
        Some(jobs) => jobs.recv().await,
        None => std::future::pending().await,
    }
}
