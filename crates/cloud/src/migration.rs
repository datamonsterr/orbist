use crate::{Destination, Id, Reason, Resource, Transition, check, digest};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct MovePlan {
    pub id: Id,
    pub workspace: Id,
    pub from: Destination,
    pub to: Destination,
    pub base: u64,
    pub epoch: u64,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Phase {
    Preflight,
    Copying,
    Paused,
    Verified,
    Fenced,
    Active,
    Aborted,
    Cleaned,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chunk {
    pub operation: Id,
    pub sealed: Vec<u8>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    pub revision: u64,
    pub manifest: [u8; 32],
}
pub trait Transfer {
    fn send(&mut self, chunks: &mut Vec<Chunk>) -> Result<(), Reason>;
    fn activated(&mut self) -> Result<(), Reason> {
        Ok(())
    }
    fn fence(&mut self) -> Result<(), Reason> {
        Ok(())
    }
}
pub struct Direct;
impl Transfer for Direct {
    fn send(&mut self, _: &mut Vec<Chunk>) -> Result<(), Reason> {
        Ok(())
    }
}
pub struct Access {
    pub allowed: bool,
    pub capacity: u64,
}
impl Default for Access {
    fn default() -> Self {
        Self {
            allowed: true,
            capacity: u64::MAX,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteReceipt {
    pub workspace: Id,
    pub operation: Id,
    pub epoch: u64,
    pub digest: [u8; 32],
}

#[derive(Serialize, Deserialize)]
struct Move {
    plan: MovePlan,
    phase: Phase,
    proof: Head,
}
#[derive(Serialize, Deserialize)]
struct State {
    destination: Destination,
    workspace: Id,
    epoch: u64,
    writable: bool,
    log: Vec<Chunk>,
    buffer: Vec<Chunk>,
    journal: Option<Move>,
    staging: Option<(MovePlan, Vec<Chunk>)>,
    activated: Option<MovePlan>,
    retired: Vec<Id>,
    #[serde(default)]
    verified: Vec<Id>,
    #[serde(default)]
    pins: Vec<Id>,
    #[serde(default)]
    receipts: Vec<WriteReceipt>,
}
fn head(log: &[Chunk]) -> Head {
    let mut h = Sha256::new();
    for c in log {
        h.update(c.operation.0.to_be_bytes());
        h.update((c.sealed.len() as u64).to_be_bytes());
        h.update(&c.sealed);
    }
    Head {
        revision: log.len() as u64,
        manifest: h.finalize().into(),
    }
}
impl State {
    fn bind(&mut self, operation: Id, epoch: u64, bytes: &[u8]) -> Result<(), Reason> {
        let receipt = WriteReceipt {
            workspace: self.workspace,
            operation,
            epoch,
            digest: Sha256::digest(bytes).into(),
        };
        match self.receipts.iter().find(|r| r.operation == operation) {
            Some(prior)
                if prior.workspace == receipt.workspace
                    && prior.digest == receipt.digest
                    && prior.epoch <= epoch =>
            {
                Ok(())
            }
            Some(_) => Err(Reason::Conflict),
            None => {
                self.receipts.push(receipt);
                Ok(())
            }
        }
    }
    fn epoch_for(&self, p: &MovePlan) -> bool {
        self.epoch == p.epoch
            || (p.epoch.checked_add(1) == Some(self.epoch)
                && self.journal.as_ref().is_some_and(|j| {
                    j.plan == *p && matches!(j.phase, Phase::Fenced | Phase::Active)
                }))
    }
    fn append(&mut self, id: Id, bytes: &[u8], buffer: bool) -> Result<(), Reason> {
        check(bytes)?;
        if let Some(c) = self
            .log
            .iter()
            .chain(&self.buffer)
            .find(|c| c.operation == id)
        {
            return if c.sealed == bytes {
                Ok(())
            } else {
                Err(Reason::Conflict)
            };
        }
        let list = if buffer {
            &mut self.buffer
        } else {
            &mut self.log
        };
        list.push(Chunk {
            operation: id,
            sealed: bytes.to_vec(),
        });
        Ok(())
    }
    fn activate(
        &mut self,
        verified: &[Id],
        buffer: &mut Vec<Chunk>,
        receipts: &[WriteReceipt],
        p: &MovePlan,
    ) -> Result<(), Reason> {
        self.epoch = p.epoch.checked_add(1).ok_or(Reason::Stale)?;
        self.log = self.staging.take().ok_or(Reason::Corrupt)?.1;
        self.verified = verified.to_vec();
        self.log.append(buffer);
        self.receipts = receipts
            .iter()
            .filter(|r| r.workspace == self.workspace)
            .copied()
            .collect();
        self.writable = true;
        self.activated = Some(*p);
        if let Some(old) = self.journal.take() {
            self.retired.push(old.plan.id);
        }
        Ok(())
    }
    fn can_move(&self) -> bool {
        self.writable
            && self
                .journal
                .as_ref()
                .is_none_or(|j| j.phase == Phase::Aborted)
    }
    fn verify(&self, target: &Self, p: &MovePlan) -> Result<(), Reason> {
        if self.destination != p.from
            || target.destination != p.to
            || p.from == p.to
            || self.workspace != p.workspace
            || target.workspace != p.workspace
            || !self.epoch_for(p)
            || self.retired.contains(&p.id)
        {
            return Err(Reason::Stale);
        }
        Ok(())
    }
    fn preflight(&mut self, t: &Self, p: &MovePlan, access: &Access) -> Result<(), Reason> {
        if t.writable || t.epoch > p.epoch || t.staging.as_ref().is_some_and(|(plan, _)| plan != p)
        {
            return Err(Reason::Locked);
        }
        let bytes = self
            .log
            .iter()
            .chain(&self.buffer)
            .map(|c| c.sealed.len() as u64)
            .sum::<u64>();
        if bytes > access.capacity {
            return Err(Reason::Full(Resource::Storage));
        }
        if self.journal.as_ref().is_none_or(|j| j.plan != *p) {
            self.begin(p)?;
        }
        Ok(())
    }
    fn begin(&mut self, p: &MovePlan) -> Result<(), Reason> {
        if !self.can_move() || p.base > self.log.len() as u64 {
            return Err(Reason::Locked);
        }
        if let Some(old) = self.journal.take() {
            if old.plan.id == p.id {
                return Err(Reason::Stale);
            }
            self.retired.push(old.plan.id);
        }
        self.journal = Some(Move {
            plan: *p,
            phase: Phase::Preflight,
            proof: head(&self.log),
        });
        Ok(())
    }
}
pub struct Store(Connection, Option<crate::hosted::Hosted>);
impl Store {
    fn empty(destination: Destination, workspace: Id, writable: bool) -> State {
        orbist_trace::skip!("An empty target cannot serve writes before activation");
        State {
            destination,
            workspace,
            epoch: u64::from(writable),
            writable,
            log: vec![],
            buffer: vec![],
            journal: None,
            staging: None,
            activated: None,
            retired: vec![],
            verified: vec![],
            pins: vec![],
            receipts: vec![],
        }
    }
    pub(crate) fn hosted(link: crate::remote::Remote, workspace: Id) -> Result<Self, Reason> {
        orbist_trace::skip!("Connection holds only the transaction lock, data stays remote");
        Ok(Self(
            Connection::open_in_memory()?,
            Some(crate::hosted::Hosted {
                link,
                workspace,
                version: std::cell::Cell::new(0),
            }),
        ))
    }

    pub fn create(path: &Path, destination: Destination, workspace: Id) -> Result<Self, Reason> {
        Self::init(path, destination, workspace, true)
    }
    pub fn stage(path: &Path, destination: Destination, workspace: Id) -> Result<Self, Reason> {
        Self::init(path, destination, workspace, false)
    }
    fn init(
        path: &Path,
        destination: Destination,
        workspace: Id,
        writable: bool,
    ) -> Result<Self, Reason> {
        orbist_trace::skip!("Provider state transitions are traced by the cloud service");
        std::fs::File::create_new(path).map_err(|_| Reason::Conflict)?;
        let store = Self(Connection::open(path)?, None);
        let tx = store.lock()?;
        tx.execute_batch(
            "CREATE TABLE state(id INTEGER PRIMARY KEY,body BLOB); PRAGMA user_version=1;",
        )?;
        store.save(&tx, &Self::empty(destination, workspace, writable))?;
        tx.commit()?;
        Ok(store)
    }
    pub fn open(path: &Path, destination: Destination, workspace: Id) -> Result<Self, Reason> {
        orbist_trace::skip!("Provider state transitions are traced by the cloud service");
        let store = Self(
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?,
            None,
        );
        let state = store.load()?;
        if state.destination != destination || state.workspace != workspace {
            return Err(Reason::Conflict);
        }
        Ok(store)
    }
    fn lock(&self) -> Result<Transaction<'_>, Reason> {
        Ok(Transaction::new_unchecked(
            &self.0,
            TransactionBehavior::Immediate,
        )?)
    }
    fn load(&self) -> Result<State, Reason> {
        orbist_trace::skip!("State includes private migration receipts");
        if let Some(remote) = &self.1 {
            let Some(bytes) = remote.read()? else {
                return Ok(Self::empty(
                    remote.link.destination,
                    remote.workspace,
                    false,
                ));
            };
            let state: State = serde_json::from_slice(&bytes).map_err(|_| Reason::Corrupt)?;
            if state.workspace != remote.workspace || state.destination != remote.link.destination {
                return Err(Reason::Conflict);
            }
            return Ok(state);
        }
        if self
            .0
            .query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))?
            != 1
        {
            return Err(Reason::Incompatible);
        }
        let body: Vec<u8> = self
            .0
            .query_row("SELECT body FROM state WHERE id=1", [], |r| r.get(0))?;
        serde_json::from_slice(&body).map_err(|_| Reason::Corrupt)
    }
    fn save(&self, db: &Connection, state: &State) -> Result<(), Reason> {
        orbist_trace::skip!("Atomic state save is traced at the publish boundary");
        if let Some(remote) = &self.1 {
            return remote.write(&serde_json::to_vec(state).map_err(|_| Reason::Corrupt)?);
        }
        db.execute(
            "INSERT OR REPLACE INTO state VALUES(1,?)",
            [serde_json::to_vec(state).map_err(|_| Reason::Corrupt)?],
        )?;
        Ok(())
    }
    fn edit(&self, f: impl FnOnce(&mut State) -> Result<(), Reason>) -> Result<(), Reason> {
        orbist_trace::skip!("Provider state transitions are traced by the cloud service");
        let tx = self.lock()?;
        let mut state = self.load()?;
        f(&mut state)?;
        self.save(&tx, &state)?;
        Ok(tx.commit()?)
    }
    pub fn write(&self, epoch: u64, id: Id, sealed: &[u8]) -> Result<(), Reason> {
        self.edit(|s| {
            if !s.writable || epoch != s.epoch {
                return Err(Reason::Stale);
            }
            s.bind(id, epoch, sealed)?;
            s.append(id, sealed, false)
        })
    }
    pub fn epoch(&self) -> Result<u64, Reason> {
        Ok(self.load()?.epoch)
    }
    pub fn write_receipt(&self, operation: Id) -> Result<Option<WriteReceipt>, Reason> {
        Ok(self
            .load()?
            .receipts
            .into_iter()
            .find(|r| r.operation == operation))
    }
    pub fn buffer(&self, id: Id, sealed: &[u8]) -> Result<(), Reason> {
        self.edit(|s| {
            if !s
                .journal
                .as_ref()
                .is_some_and(|j| matches!(j.phase, Phase::Paused | Phase::Verified))
            {
                return Err(Reason::Locked);
            }
            s.append(id, sealed, true)
        })
    }
    pub fn head(&self) -> Result<Head, Reason> {
        let s = self.load()?;
        Ok(head(s.staging.as_ref().map_or(&s.log, |(_, log)| log)))
    }
    pub fn read(&self, id: Id) -> Result<Vec<u8>, Reason> {
        self.load()?
            .log
            .into_iter()
            .find(|c| c.operation == id && !c.sealed.is_empty())
            .map(|c| c.sealed)
            .ok_or(Reason::Unavailable)
    }
    pub fn plan(&self, target: &Self, id: Id) -> Result<MovePlan, Reason> {
        let s = self.load()?;
        let t = target.load()?;
        let p = MovePlan {
            id,
            workspace: s.workspace,
            from: s.destination,
            to: t.destination,
            base: s.log.len() as u64,
            epoch: s.epoch,
        };
        s.verify(&t, &p)?;
        if !s.can_move() || t.writable {
            return Err(Reason::Locked);
        }
        Ok(p)
    }
    pub fn receipt(&self, p: &MovePlan) -> Result<Option<Phase>, Reason> {
        let state = self.load()?;
        if state.activated == Some(*p) {
            return Ok(Some(Phase::Active));
        }
        Ok(state.journal.filter(|j| j.plan == *p).map(|j| j.phase))
    }
    pub fn advance(
        &self,
        target: &Self,
        p: &MovePlan,
        consent: &MovePlan,
        access: &Access,
        transfer: &mut impl Transfer,
    ) -> Result<Phase, Reason> {
        orbist_trace::skip!("Provider state transitions are traced by the cloud service");
        if p != consent || !access.allowed {
            return Err(Reason::Denied);
        }
        let source_tx = self.lock()?;
        let mut s = self.load()?;
        let target_tx = target.lock()?;
        let mut t = target.load()?;
        s.verify(&t, p)?;
        if t.activated == Some(*p)
            && s.journal
                .as_ref()
                .is_some_and(|j| j.plan == *p && matches!(j.phase, Phase::Fenced | Phase::Active))
        {
            s.journal.as_mut().ok_or(Reason::Stale)?.phase = Phase::Active;
            s.epoch = s.epoch.max(p.epoch.checked_add(1).ok_or(Reason::Stale)?);
            s.buffer.clear();
            self.save(&source_tx, &s)?;
            source_tx.commit()?;
            return Ok(Phase::Active);
        }
        s.preflight(&t, p, access)?;
        let journal = s.journal.as_mut().ok_or(Reason::Stale)?;
        let phase = match journal.phase {
            Phase::Preflight => {
                let proof = head(&s.log);
                self.save(&source_tx, &s)?;
                source_tx.commit()?;
                let mut copy = s.log;
                transfer.send(&mut copy)?;
                if head(&copy) != proof {
                    return Err(Reason::Corrupt);
                }
                t.staging = Some((*p, copy));
                target.save(&target_tx, &t)?;
                target_tx.commit()?;
                self.edit(|state| {
                    let j = state.journal.as_mut().ok_or(Reason::Stale)?;
                    if j.plan != *p || j.phase != Phase::Preflight {
                        return Err(Reason::Stale);
                    }
                    j.phase = Phase::Copying;
                    Ok(())
                })?;
                return Ok(Phase::Copying);
            }
            Phase::Copying => {
                s.writable = false;
                Phase::Paused
            }
            Phase::Paused => {
                let mut copy = s.log.clone();
                transfer.send(&mut copy)?;
                journal.proof = head(&s.log);
                if head(&copy) != journal.proof {
                    return Err(Reason::Corrupt);
                }
                t.staging = Some((*p, copy));
                Phase::Verified
            }
            Phase::Verified | Phase::Fenced => {
                let (plan, copy) = t.staging.as_ref().ok_or(Reason::Corrupt)?;
                if plan != p
                    || head(copy) != journal.proof
                    || head(&s.log) != journal.proof
                    || s.writable
                {
                    return Err(Reason::Corrupt);
                }
                if journal.phase == Phase::Verified {
                    transfer.fence()?;
                    s.epoch = p.epoch.checked_add(1).ok_or(Reason::Stale)?;
                    Phase::Fenced
                } else {
                    t.activate(&s.verified, &mut s.buffer, &s.receipts, p)?;
                    Phase::Active
                }
            }
            _ => return Err(Reason::Stale),
        };
        journal.phase = phase;
        target.save(&target_tx, &t)?;
        target_tx.commit()?;
        if phase == Phase::Active {
            transfer.activated()?;
        }
        self.save(&source_tx, &s)?;
        source_tx.commit()?;
        Ok(phase)
    }
    pub fn abort(&self, target: &Self, p: &MovePlan) -> Result<(), Reason> {
        self.edit(|s| {
            let j = s.journal.as_mut().ok_or(Reason::Stale)?;
            if j.plan != *p
                || !matches!(
                    j.phase,
                    Phase::Preflight | Phase::Copying | Phase::Paused | Phase::Verified
                )
            {
                return Err(Reason::Locked);
            }
            target.edit(|t| {
                if t.writable
                    || t.destination != p.to
                    || t.workspace != p.workspace
                    || t.staging.as_ref().is_some_and(|(plan, _)| plan != p)
                {
                    return Err(Reason::Conflict);
                }
                t.staging = None;
                Ok(())
            })?;
            j.phase = Phase::Aborted;
            s.writable = true;
            s.log.append(&mut s.buffer);
            Ok(())
        })
    }
    pub fn cleanup(&self, p: &MovePlan, confirmed: bool) -> Result<(), Reason> {
        orbist_trace::skip!("Provider state transitions are traced by the cloud service");
        self.edit(|s| {
            let j = s.journal.as_mut().ok_or(Reason::Stale)?;
            if !confirmed
                || j.plan != *p
                || j.phase != Phase::Active
                || s.writable
                || s.staging.is_some()
            {
                return Err(Reason::Denied);
            }
            s.log.clear();
            s.verified.clear();
            s.receipts.clear();
            s.buffer.clear();
            j.phase = Phase::Cleaned;
            Ok(())
        })
    }
}

pub struct ReadPin<'a>(&'a Store, Id);
impl Drop for ReadPin<'_> {
    fn drop(&mut self) {
        let _release = self.0.edit(|s| {
            let i = s
                .pins
                .iter()
                .position(|id| *id == self.1)
                .ok_or(Reason::Stale)?;
            s.pins.swap_remove(i);
            Ok(())
        });
    }
}
impl Store {
    pub fn confirm_copy(&self, id: Id, bytes: &[u8]) -> Result<(), Reason> {
        check(bytes)?;
        self.edit(|s| {
            if !s.can_move() {
                return Err(Reason::Locked);
            }
            if !s
                .log
                .iter()
                .any(|chunk| chunk.operation == id && chunk.sealed == bytes)
            {
                return Err(Reason::Corrupt);
            }
            if !s.verified.contains(&id) {
                s.verified.push(id);
            }
            Ok(())
        })
    }
    pub fn latest_copy(&self) -> Result<Option<(Id, Vec<u8>)>, Reason> {
        let state = self.load()?;
        let Some(id) = state.verified.last().copied() else {
            return Ok(None);
        };
        state
            .log
            .into_iter()
            .find(|c| c.operation == id && !c.sealed.is_empty())
            .map(|c| Some((id, c.sealed)))
            .ok_or(Reason::Unavailable)
    }
    pub fn pin_copy(&self, id: Id) -> Result<ReadPin<'_>, Reason> {
        self.edit(|s| {
            if !s.verified.contains(&id) || !s.can_move() {
                return Err(Reason::Stale);
            }
            s.pins.push(id);
            Ok(())
        })?;
        Ok(ReadPin(self, id))
    }
    pub fn retain_verified(&self, keep: usize) -> Result<usize, Reason> {
        let mut removed = 0;
        self.edit(|s| {
            if !s.can_move() {
                return Err(Reason::Locked);
            }
            let mut remaining = keep.max(1);
            for chunk in s.log.iter_mut().rev() {
                if !s.verified.contains(&chunk.operation) {
                    continue;
                }
                if remaining > 0 {
                    remaining -= 1;
                    continue;
                }
                if s.pins.contains(&chunk.operation) {
                    continue;
                }
                chunk.sealed.clear();
                s.verified.retain(|id| *id != chunk.operation);
                removed += 1;
            }
            Ok(())
        })?;
        Ok(removed)
    }
}

impl Store {
    pub fn publish(
        &self,
        destination: Destination,
        workspace: Id,
        authority: u64,
        previous: Option<Id>,
        operation: Id,
        sealed: &[u8],
    ) -> Result<(), Reason> {
        self.edit(|s| {
            if s.workspace != workspace
                || s.destination != destination
                || !s.writable
                || s.epoch != authority
                || !s.can_move()
            {
                return Err(Reason::Stale);
            }
            let latest = s.verified.last().copied();
            if latest != previous && latest != Some(operation) {
                return Err(Reason::Stale);
            }
            s.bind(operation, authority, sealed)?;
            s.append(operation, sealed, false)?;
            if latest != Some(operation) {
                if s.verified.contains(&operation) {
                    return Err(Reason::Stale);
                }
                s.verified.push(operation);
            }
            Ok(())
        })?;
        if self.read(operation)? != sealed {
            return Err(Reason::Corrupt);
        }
        Ok(())
    }
}

impl Store {
    pub fn publish_at(
        &self,
        destination: Destination,
        workspace: Id,
        authority: u64,
        expected: u64,
        operation: Id,
        sealed: &[u8],
    ) -> Result<u64, Reason> {
        let mut revision = 0;
        self.edit(|s| {
            if s.workspace != workspace
                || s.destination != destination
                || !s.writable
                || s.epoch != authority
                || !s.can_move()
            {
                return Err(Reason::Stale);
            }
            let retry = s.verified.last() == Some(&operation);
            if !retry && s.verified.len() as u64 != expected {
                return Err(Reason::Stale);
            }
            s.bind(operation, authority, sealed)?;
            s.append(operation, sealed, false)?;
            if !retry {
                if s.verified.contains(&operation) {
                    return Err(Reason::Stale);
                }
                s.verified.push(operation);
            }
            revision = s.verified.len() as u64;
            Ok(())
        })?;
        Ok(revision)
    }
    pub fn copies(&self) -> Result<(u64, Option<Vec<u8>>), Reason> {
        let state = self.load()?;
        let count = state.verified.len() as u64;
        let latest = state.verified.last().and_then(|id| {
            state
                .log
                .iter()
                .find(|c| c.operation == *id && !c.sealed.is_empty())
                .map(|c| c.sealed.clone())
        });
        Ok((count, latest))
    }
    pub fn chunk(&self, wanted: &[u8; 32]) -> Result<Vec<u8>, Reason> {
        self.load()?
            .log
            .into_iter()
            .find(|c| !c.sealed.is_empty() && digest(&c.sealed) == *wanted)
            .map(|c| c.sealed)
            .ok_or(Reason::Unavailable)
    }
    pub fn stored_bytes(&self) -> Result<u64, Reason> {
        Ok(self.load()?.log.iter().map(|c| c.sealed.len() as u64).sum())
    }
    pub fn step(
        &self,
        workspace: Id,
        authority: u64,
        operation: Id,
        step: &Transition,
    ) -> Result<WriteReceipt, Reason> {
        let mut receipt = None;
        self.edit(|s| {
            if s.workspace != workspace {
                return Err(Reason::Stale);
            }
            if let Some(prior) = s.receipts.iter().find(|r| r.operation == operation) {
                if prior.digest != step.input() {
                    return Err(Reason::Conflict);
                }
                receipt = Some(*prior);
                return Ok(());
            }
            if s.epoch != authority {
                return Err(Reason::Stale);
            }
            let latest = s
                .verified
                .last()
                .and_then(|id| s.log.iter().find(|c| c.operation == *id))
                .map_or([0; 32], |c| digest(&c.sealed));
            let proven = step.proof().is_none_or(|p| p == latest);
            match step {
                Transition::Freeze if s.writable => s.writable = false,
                Transition::Fence if !s.writable => {
                    s.epoch = authority.checked_add(1).ok_or(Reason::Stale)?;
                }
                Transition::Activate(_) | Transition::Resume(_) if !s.writable && proven => {
                    s.writable = true;
                }
                Transition::Freeze | Transition::Fence => return Err(Reason::Locked),
                _ if !proven => return Err(Reason::Corrupt),
                _ => return Err(Reason::Locked),
            }
            s.bind(operation, authority, &step.preimage())?;
            receipt = s
                .receipts
                .iter()
                .find(|r| r.operation == operation)
                .copied();
            Ok(())
        })?;
        receipt.ok_or(Reason::Corrupt)
    }
}

impl Store {
    pub fn verified_copies(&self) -> Result<Vec<Vec<u8>>, Reason> {
        let state = self.load()?;
        Ok(state
            .verified
            .iter()
            .filter_map(|id| {
                state
                    .log
                    .iter()
                    .find(|c| c.operation == *id && !c.sealed.is_empty())
                    .map(|c| c.sealed.clone())
            })
            .collect())
    }
}
