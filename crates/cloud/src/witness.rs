use crate::{
    Capability, Destination, Effective, Id, Plan, Platform, Provider, ProviderKind, Reason,
    Service, SignedBallot, SignedVote, Summary, Witness,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, KeyInit, Mac};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BallotRequest {
    pub workspace: String,
    pub topology: Vec<String>,
    pub candidate: String,
    pub generation: u64,
    pub watermark: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WitnessVote {
    pub topology: Vec<String>,
    pub workspace: String,
    pub witness: String,
    pub generation: u64,
    pub granted: bool,
    pub promised: u64,
    pub watermark: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WitnessState {
    pub workspace: String,
    pub topology: Vec<String>,
    pub promised: u64,
    pub candidate: Option<String>,
    pub watermark: u64,
}

#[derive(Serialize, Deserialize)]
struct SignedEnvelope<T> {
    payload: T,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mac: Option<String>,
}

fn sign_payload<T: Serialize>(payload: &T, key: Option<&[u8]>) -> Result<Vec<u8>, Reason> {
    orbist_trace::skip!("Serializes and signs a witness ballot or vote payload");
    let raw = serde_json::to_vec(payload).map_err(|_| Reason::Invalid)?;
    let mac = match key {
        Some(secret) => {
            let mut signer = HmacSha256::new_from_slice(secret).map_err(|_| Reason::Invalid)?;
            signer.update(&raw);
            Some(STANDARD.encode(signer.finalize().into_bytes()))
        }
        None => None,
    };
    serde_json::to_vec(&SignedEnvelope { payload, mac }).map_err(|_| Reason::Invalid)
}

fn verify_payload<T: Serialize + for<'de> Deserialize<'de>>(
    bytes: &[u8],
    expected_key: Option<&[u8]>,
) -> Result<T, Reason> {
    orbist_trace::skip!("Verifies signed witness ballot or vote envelope");
    if bytes.is_empty() || bytes.len() > 64 * 1024 {
        return Err(Reason::Invalid);
    }
    let env: SignedEnvelope<T> = serde_json::from_slice(bytes).map_err(|_| Reason::Invalid)?;
    if let Some(secret) = expected_key {
        let tag = env
            .mac
            .as_deref()
            .and_then(|s| STANDARD.decode(s).ok())
            .ok_or(Reason::Denied)?;
        let raw = serde_json::to_vec(&env.payload).map_err(|_| Reason::Invalid)?;
        let mut verifier = HmacSha256::new_from_slice(secret).map_err(|_| Reason::Invalid)?;
        verifier.update(&raw);
        verifier.verify_slice(&tag).map_err(|_| Reason::Denied)?;
    }
    Ok(env.payload)
}

impl BallotRequest {
    pub fn into_signed(&self, key: Option<&[u8]>) -> Result<SignedBallot, Reason> {
        orbist_trace::skip!("Encodes BallotRequest into SignedBallot");
        Ok(SignedBallot(sign_payload(self, key)?))
    }
}

impl SignedBallot {
    pub fn decode(&self, expected_key: Option<&[u8]>) -> Result<BallotRequest, Reason> {
        orbist_trace::skip!("Decodes and verifies SignedBallot");
        let req: BallotRequest = verify_payload(&self.0, expected_key)?;
        if !valid_workspace(&req.workspace)
            || req.candidate.trim().is_empty()
            || req.topology.is_empty()
        {
            return Err(Reason::Invalid);
        }
        Ok(req)
    }
}

impl WitnessVote {
    pub fn into_signed(&self, key: Option<&[u8]>) -> Result<SignedVote, Reason> {
        orbist_trace::skip!("Encodes WitnessVote into SignedVote");
        Ok(SignedVote(sign_payload(self, key)?))
    }
}

impl SignedVote {
    pub fn decode(&self, expected_key: Option<&[u8]>) -> Result<WitnessVote, Reason> {
        orbist_trace::skip!("Decodes and verifies SignedVote");
        let vote: WitnessVote = verify_payload(&self.0, expected_key)?;
        if !valid_workspace(&vote.workspace) || vote.witness.trim().is_empty() {
            return Err(Reason::Invalid);
        }
        Ok(vote)
    }
}

pub(crate) fn valid_workspace(name: &str) -> bool {
    orbist_trace::skip!("Checks the workspace path segment without logging it");
    !matches!(name, "" | "." | "..")
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

pub struct WitnessBook(Mutex<Connection>);

impl WitnessBook {
    pub fn memory() -> Result<Self, Reason> {
        orbist_trace::skip!("Opens an in-memory SQLite store for witness votes");
        Self::init(Connection::open_in_memory()?)
    }

    pub fn open(path: &Path) -> Result<Self, Reason> {
        orbist_trace::skip!("Opens a durable SQLite store for witness votes");
        Self::init(Connection::open(path)?)
    }

    fn init(db: Connection) -> Result<Self, Reason> {
        orbist_trace::skip!("Initializes minimal schema for cloud witness state");
        db.execute_batch(
            "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS witness_state(
                 workspace TEXT PRIMARY KEY,
                 topology TEXT NOT NULL,
                 promised INTEGER NOT NULL,
                 candidate TEXT,
                 watermark INTEGER NOT NULL
             );
             COMMIT;",
        )?;
        Ok(Self(Mutex::new(db)))
    }

    pub fn state(&self, workspace: &str) -> Result<Option<WitnessState>, Reason> {
        orbist_trace::skip!("Reads stored cloud witness vote state for a workspace");
        let db = self.0.lock().map_err(|_| Reason::Unavailable)?;
        read_state(&db, workspace)
    }

    pub fn record_watermark(&self, workspace: &str, watermark: u64) -> Result<(), Reason> {
        orbist_trace::event!("cloud.witness_watermark", "watermark": watermark);
        if !valid_workspace(workspace) {
            return Err(Reason::Invalid);
        }
        let db = self.0.lock().map_err(|_| Reason::Unavailable)?;
        db.execute(
            "UPDATE witness_state SET watermark = MAX(watermark, ?2) WHERE workspace = ?1",
            params![
                workspace,
                i64::try_from(watermark).map_err(|_| Reason::Invalid)?
            ],
        )?;
        Ok(())
    }

    pub fn vote(
        &self,
        witness_id: &str,
        expected_key: Option<&[u8]>,
        request: &SignedBallot,
    ) -> Result<SignedVote, Reason> {
        if expected_key.is_none_or(<[u8]>::is_empty) {
            return Err(Reason::Denied);
        }
        let req = request.decode(expected_key)?;
        if witness_id.trim().is_empty() {
            return Err(Reason::Invalid);
        }
        let mut db = self.0.lock().map_err(|_| Reason::Unavailable)?;
        let tx = db.transaction()?;
        let current = read_state(&tx, &req.workspace)?.unwrap_or_else(|| WitnessState {
            workspace: req.workspace.clone(),
            ..WitnessState::default()
        });
        let topology_matches = current.topology.is_empty() || current.topology == req.topology;
        let member = matches!(req.topology.as_slice(), [a,b,w] if w == witness_id && a != b && a != w && b != w && !a.is_empty() && !b.is_empty() && (a == &req.candidate || b == &req.candidate));
        let grant = member
            && topology_matches
            && req.generation > 0
            && req.watermark >= current.watermark
            && (req.generation > current.promised
                || (req.generation == current.promised
                    && current.candidate.as_deref() == Some(req.candidate.as_str())));

        let next = if grant {
            let updated = WitnessState {
                workspace: req.workspace.clone(),
                topology: req.topology.clone(),
                promised: req.generation,
                candidate: Some(req.candidate.clone()),
                watermark: req.watermark.max(current.watermark),
            };
            let topology_json =
                serde_json::to_string(&updated.topology).map_err(|_| Reason::Invalid)?;
            tx.execute(
                "INSERT INTO witness_state(workspace, topology, promised, candidate, watermark)
                 VALUES(?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(workspace) DO UPDATE SET
                     topology = excluded.topology,
                     promised = excluded.promised,
                     candidate = excluded.candidate,
                     watermark = excluded.watermark",
                params![
                    updated.workspace,
                    topology_json,
                    i64::try_from(updated.promised).map_err(|_| Reason::Invalid)?,
                    updated.candidate,
                    i64::try_from(updated.watermark).map_err(|_| Reason::Invalid)?,
                ],
            )?;
            updated
        } else {
            current
        };
        tx.commit()?;
        orbist_trace::event!(
            "cloud.witness_vote",
            "witness": witness_id,
            "generation": req.generation,
            "granted": grant,
            "promised": next.promised
        );
        WitnessVote {
            topology: next.topology,
            workspace: req.workspace,
            witness: witness_id.to_owned(),
            generation: req.generation,
            granted: grant,
            promised: next.promised,
            watermark: next.watermark,
            candidate: next.candidate,
        }
        .into_signed(expected_key)
    }
}

fn read_state(db: &Connection, workspace: &str) -> Result<Option<WitnessState>, Reason> {
    orbist_trace::skip!("Queries SQLite witness_state row");
    db.query_row(
        "SELECT workspace, topology, promised, candidate, watermark FROM witness_state WHERE workspace = ?1",
        params![workspace],
        |row| {
            let topology_raw: String = row.get(1)?;
            let promised: u64 = row.get(2)?;
            let candidate: Option<String> = row.get(3)?;
            let watermark: u64 = row.get(4)?;
            Ok((row.get::<_, String>(0)?, topology_raw, promised, candidate, watermark))
        },
    )
    .optional()?
    .map(|(workspace, topology_raw, promised, candidate, watermark)| {
        let topology: Vec<String> =
            serde_json::from_str(&topology_raw).map_err(|_| Reason::Corrupt)?;
        Ok(WitnessState {
            workspace,
            topology,
            promised,
            candidate,
            watermark,
        })
    })
    .transpose()
}

pub struct FakeProvider {
    service: Service,
    witness_id: String,
    key: Option<Vec<u8>>,
    offline: AtomicBool,
    book: WitnessBook,
}

struct AutoProvision;

impl Platform for AutoProvision {
    fn ensure(&mut self, _: Destination, binding: crate::Binding) -> Result<Id, Reason> {
        orbist_trace::skip!("Fake binding allocation");
        Id::new(u64::from(binding as u8) + 1)
    }
}

impl FakeProvider {
    pub fn managed(witness_id: impl Into<String>) -> Result<Self, Reason> {
        orbist_trace::skip!("Constructs in-memory FakeProvider with managed witness support");
        let mut service = Service::new(Destination {
            kind: ProviderKind::OrbistManaged,
            instance: Id::default(),
        });
        service.provision(&Plan::free(), &mut AutoProvision)?;
        Ok(Self {
            service,
            witness_id: witness_id.into(),
            key: None,
            offline: AtomicBool::new(false),
            book: WitnessBook::memory()?,
        })
    }

    pub fn open(witness_id: impl Into<String>, path: &Path) -> Result<Self, Reason> {
        orbist_trace::skip!("Constructs SQLite-backed FakeProvider with witness state persistence");
        let mut service = Service::new(Destination {
            kind: ProviderKind::OrbistManaged,
            instance: Id::default(),
        });
        service.provision(&Plan::free(), &mut AutoProvision)?;
        Ok(Self {
            service,
            witness_id: witness_id.into(),
            key: None,
            offline: AtomicBool::new(false),
            book: WitnessBook::open(path)?,
        })
    }

    pub fn local(witness_id: impl Into<String>) -> Result<Self, Reason> {
        orbist_trace::skip!(
            "Constructs local-only FakeProvider where cloud witness is unsupported"
        );
        let mut service = Service::new(Destination {
            kind: ProviderKind::Local,
            instance: Id::default(),
        });
        service.provision(&Plan::free(), &mut AutoProvision)?;
        Ok(Self {
            service,
            witness_id: witness_id.into(),
            key: None,
            offline: AtomicBool::new(false),
            book: WitnessBook::memory()?,
        })
    }

    #[must_use]
    pub fn with_key(mut self, key: impl Into<Vec<u8>>) -> Self {
        orbist_trace::skip!("Secret witness key material");
        self.key = Some(key.into());
        self
    }

    pub fn set_offline(&self, offline: bool) {
        orbist_trace::event!("cloud.fake_witness_offline", "offline": offline);
        self.offline.store(offline, Ordering::SeqCst);
    }

    pub fn state(&self, workspace: &str) -> Result<Option<WitnessState>, Reason> {
        orbist_trace::skip!("Exposes persisted witness state for verification");
        self.book.state(workspace)
    }

    pub fn record_watermark(&self, workspace: &str, watermark: u64) -> Result<(), Reason> {
        orbist_trace::skip!("Updates fake witness watermark");
        if self.offline.load(Ordering::SeqCst) {
            return Err(Reason::Offline);
        }
        self.book.record_watermark(workspace, watermark)
    }
}

impl Witness for FakeProvider {
    fn vote(&self, request: &SignedBallot) -> Result<SignedVote, Reason> {
        orbist_trace::skip!("Dispatches witness vote on FakeProvider after connectivity check");
        if self.service.destination().kind == ProviderKind::Local {
            return Err(Reason::Unsupported);
        }
        if self.offline.load(Ordering::SeqCst) {
            return Err(Reason::Offline);
        }
        self.service.offer(Capability::Witness).status?;
        self.book
            .vote(&self.witness_id, self.key.as_deref(), request)
    }
}

impl Provider for FakeProvider {
    fn destination(&self) -> Destination {
        orbist_trace::skip!(
            "Fake provider delegates capability reporting and provisioning to Service"
        );
        self.service.destination()
    }
    fn provision(&mut self, plan: &Plan, platform: &mut dyn Platform) -> Result<(), Reason> {
        orbist_trace::skip!(
            "Fake provider delegates capability reporting and provisioning to Service"
        );
        self.service.provision(plan, platform)
    }
    fn health(&self) -> Result<(), Reason> {
        orbist_trace::skip!(
            "Fake provider delegates capability reporting and provisioning to Service"
        );
        if self.offline.load(Ordering::SeqCst) {
            return Err(Reason::Offline);
        }
        self.service.health()
    }
    fn summary(&self) -> Summary {
        orbist_trace::skip!(
            "Fake provider delegates capability reporting and provisioning to Service"
        );
        self.service.summary()
    }
    fn offer(&self, capability: Capability) -> Effective {
        orbist_trace::skip!(
            "Fake provider delegates capability reporting and provisioning to Service"
        );
        let mut offered = self.service.offer(capability);
        if self.offline.load(Ordering::SeqCst) && offered.status.is_ok() {
            offered.status = Err(Reason::Offline);
        }
        offered
    }
}
