use ring::rand::{SecureRandom, SystemRandom};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Bound::{Excluded, Unbounded};

pub const MAX_REMOVALS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardChange<T> {
    Changed {
        id: String,
        card_seq: u64,
        payload: T,
    },
    Removed {
        id: String,
        card_seq: u64,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Unservable;

impl std::fmt::Display for Unservable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        orbist_trace::skip!(
            "<Unservable as std :: fmt :: Display>::fmt only renders text for display or debug output and changes no state"
        );
        f.write_str("card cursor is unservable")
    }
}

impl std::error::Error for Unservable {}

struct Staging<T> {
    announced: Option<String>,
    cards: BTreeMap<String, T>,
    fences: Fences,
}

#[derive(Default)]
struct Fences {
    last: HashMap<String, u64>,
    removals: BTreeSet<(u64, String)>,
    floor: u64,
}

impl Fences {
    fn admit(&mut self, id: &str, seq: u64) -> bool {
        orbist_trace::skip!(
            "Fences::admit is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        let fresh = match self.last.get(id) {
            Some(last) => seq > *last,
            None => seq > self.floor,
        };
        if fresh {
            self.last.insert(id.to_owned(), seq);
        }
        fresh
    }

    fn removed(&mut self, id: &str, seq: u64) {
        orbist_trace::skip!(
            "Fences::removed is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        self.removals.insert((seq, id.to_owned()));
        while self.removals.len() > MAX_REMOVALS {
            let Some((s, i)) = self.removals.pop_first() else {
                break;
            };
            if self.last.get(&i) == Some(&s) {
                self.last.remove(&i);
            }
            self.floor = self.floor.max(s);
        }
    }
}

pub struct MachineCards<T> {
    generation: [u8; 16],
    last_seq: u64,
    remote: Option<(String, u64)>,
    staging: Option<Staging<T>>,
    rejected: bool,
    fences: Fences,
    held: BTreeMap<String, T>,
    by_seq: BTreeMap<u64, String>,
    seq_of: HashMap<String, u64>,
    gone: BTreeSet<u64>,
    floor: u64,
}

impl<T: Clone + PartialEq> MachineCards<T> {
    pub fn new() -> Result<Self, ring::error::Unspecified> {
        orbist_trace::skip!(
            "MachineCards < T >::new only constructs a machine card bookkeeping value with no transition to record"
        );
        let mut generation = [0; 16];
        SystemRandom::new().fill(&mut generation)?;
        Ok(Self {
            generation,
            last_seq: 0,
            remote: None,
            staging: None,
            rejected: false,
            fences: Fences::default(),
            held: BTreeMap::new(),
            by_seq: BTreeMap::new(),
            seq_of: HashMap::new(),
            gone: BTreeSet::new(),
            floor: 0,
        })
    }

    #[must_use]
    pub fn generation(&self) -> &[u8; 16] {
        orbist_trace::skip!(
            "MachineCards < T >::generation is a read-only or arithmetic helper for the machine card bookkeeping; its caller records any transition"
        );
        &self.generation
    }
    #[must_use]
    pub fn seq(&self) -> u64 {
        orbist_trace::skip!(
            "MachineCards < T >::seq is a read-only or arithmetic helper for the machine card bookkeeping; its caller records any transition"
        );
        self.last_seq
    }
    #[must_use]
    pub fn cards(&self) -> &BTreeMap<String, T> {
        orbist_trace::skip!(
            "MachineCards < T >::cards is a read-only or arithmetic helper for the machine card bookkeeping; its caller records any transition"
        );
        &self.held
    }

    #[must_use]
    pub fn ordered_cards(&self) -> Vec<(u64, &T)> {
        orbist_trace::skip!(
            "MachineCards < T >::ordered_cards is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        self.by_seq
            .iter()
            .filter_map(|(&seq, id)| self.held.get(id).map(|card| (seq, card)))
            .collect()
    }

    #[must_use]
    pub fn resume_from(&self) -> Option<(String, u64)> {
        orbist_trace::skip!(
            "MachineCards < T >::resume_from is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        self.remote.clone()
    }

    #[must_use]
    pub fn needs_replay(&self) -> bool {
        orbist_trace::skip!(
            "MachineCards < T >::needs_replay is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        self.remote.is_none() && self.staging.is_none()
    }

    pub fn snapshot(
        &mut self,
        epoch: String,
        seq: u64,
        cards: impl IntoIterator<Item = (String, T)>,
    ) -> Result<Vec<CardChange<T>>, Unservable> {
        orbist_trace::skip!(
            "MachineCards < T >::snapshot is a read-only or arithmetic helper for the machine card bookkeeping; its caller records any transition"
        );
        if epoch.is_empty()
            || self
                .remote
                .as_ref()
                .is_some_and(|(previous, last)| previous == &epoch && seq < *last)
        {
            return Err(Unservable);
        }
        let mut snapshot = BTreeMap::new();
        for (id, payload) in cards {
            if id.is_empty() || snapshot.insert(id, payload).is_some() {
                return Err(Unservable);
            }
        }
        self.reset(epoch.clone());
        for (id, payload) in snapshot {
            self.changed(id, seq.max(1), payload);
        }
        Ok(self.caught_up(epoch, seq))
    }

    pub fn reset(&mut self, epoch: String) {
        orbist_trace::event!("remote.card.epoch_reset");
        self.stage(Some(epoch));
    }
    pub fn begin_replay(&mut self) {
        orbist_trace::skip!(
            "MachineCards < T >::begin_replay is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        self.stage(None);
    }

    fn stage(&mut self, announced: Option<String>) {
        orbist_trace::skip!(
            "MachineCards < T >::stage is a read-only or arithmetic helper for the machine card bookkeeping; its caller records any transition"
        );
        self.staging = Some(Staging {
            announced,
            cards: BTreeMap::new(),
            fences: Fences::default(),
        });
        self.rejected = false;
        self.remote = None;
    }

    pub fn disconnected(&mut self) {
        orbist_trace::event!("remote.card.disconnected", "staging": self.staging.is_some());
        if self.staging.take().is_some() {
            self.rejected = true;
        }
    }

    pub fn changed(&mut self, id: String, seq: u64, payload: T) -> Vec<CardChange<T>> {
        orbist_trace::skip!(
            "MachineCards < T >::changed is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        if self.rejected {
            return Vec::new();
        }
        if let Some(st) = &mut self.staging {
            if st.fences.admit(&id, seq)
                || (st.fences.last.get(&id) == Some(&seq) && st.cards.contains_key(&id))
            {
                st.cards.insert(id, payload);
            }
            return Vec::new();
        }
        if !(self.fences.admit(&id, seq)
            || self.fences.last.get(&id) == Some(&seq)
                && self.held.get(&id).is_some_and(|old| old != &payload))
        {
            return Vec::new();
        }
        vec![self.apply(id, payload)]
    }

    pub fn removed(&mut self, id: String, seq: u64) -> Vec<CardChange<T>> {
        orbist_trace::skip!(
            "MachineCards < T >::removed is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        if self.rejected {
            return Vec::new();
        }
        if let Some(st) = &mut self.staging {
            if st.fences.admit(&id, seq) {
                st.fences.removed(&id, seq);
                st.cards.remove(&id);
            }
            return Vec::new();
        }
        if !self.fences.admit(&id, seq) {
            return Vec::new();
        }
        self.fences.removed(&id, seq);
        self.remove(id).into_iter().collect()
    }

    pub fn caught_up(&mut self, epoch: String, remote_seq: u64) -> Vec<CardChange<T>> {
        orbist_trace::skip!(
            "MachineCards < T >::caught_up is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        if self.rejected {
            return Vec::new();
        }
        let Some(st) = self.staging.take() else {
            if self.remote.as_ref().is_some_and(|(e, _)| *e != epoch) {
                self.rejected = true;
                self.remote = None;
            } else if self.remote.as_ref().is_none_or(|(_, s)| remote_seq >= *s) {
                self.remote = Some((epoch, remote_seq));
            }
            return Vec::new();
        };
        if st.announced.is_some_and(|e| e != epoch) {
            self.rejected = true;
            return Vec::new();
        }
        self.fences = st.fences;
        self.fences.floor = self.fences.floor.max(remote_seq);
        self.remote = Some((epoch, remote_seq));
        self.commit(st.cards)
    }

    fn commit(&mut self, cards: BTreeMap<String, T>) -> Vec<CardChange<T>> {
        orbist_trace::skip!(
            "MachineCards < T >::commit is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        let drop: Vec<_> = self
            .held
            .keys()
            .filter(|id| !cards.contains_key(*id))
            .cloned()
            .collect();
        let mut out: Vec<_> = drop.into_iter().filter_map(|id| self.remove(id)).collect();
        let mut kept: Vec<_> = cards.into_iter().collect();
        kept.sort_by_key(|(id, _)| self.fences.last[id]);
        for (id, payload) in kept {
            if self.held.get(&id) != Some(&payload) {
                out.push(self.apply(id, payload));
            }
        }
        out
    }

    pub fn catch_up(
        &self,
        generation: &[u8; 16],
        after: u64,
    ) -> Result<Vec<CardChange<T>>, Unservable> {
        orbist_trace::skip!(
            "MachineCards < T >::catch_up is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        if *generation != self.generation || after > self.last_seq || after < self.floor {
            return Err(Unservable);
        }
        Ok(self
            .by_seq
            .range((Excluded(after), Unbounded))
            .map(|(&card_seq, id)| match self.held.get(id) {
                Some(payload) => CardChange::Changed {
                    id: id.clone(),
                    card_seq,
                    payload: payload.clone(),
                },
                None => CardChange::Removed {
                    id: id.clone(),
                    card_seq,
                },
            })
            .collect())
    }

    fn next(&mut self, id: &str) -> u64 {
        orbist_trace::skip!(
            "MachineCards < T >::next is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        self.last_seq += 1;
        if let Some(old) = self.seq_of.insert(id.to_owned(), self.last_seq) {
            self.by_seq.remove(&old);
            self.gone.remove(&old);
        }
        self.by_seq.insert(self.last_seq, id.to_owned());
        self.last_seq
    }

    fn apply(&mut self, id: String, payload: T) -> CardChange<T> {
        orbist_trace::skip!(
            "MachineCards < T >::apply is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        self.held.insert(id.clone(), payload.clone());
        CardChange::Changed {
            card_seq: self.next(&id),
            id,
            payload,
        }
    }

    fn remove(&mut self, id: String) -> Option<CardChange<T>> {
        orbist_trace::skip!(
            "MachineCards < T >::remove is a deterministic or low-level step of the machine card bookkeeping and its owning caller records the resulting state change"
        );
        self.held.remove(&id)?;
        let card_seq = self.next(&id);
        self.gone.insert(card_seq);
        while self.gone.len() > MAX_REMOVALS {
            let Some(s) = self.gone.pop_first() else {
                break;
            };
            if let Some(i) = self.by_seq.remove(&s) {
                self.seq_of.remove(&i);
            }
            self.floor = self.floor.max(s);
        }
        Some(CardChange::Removed { id, card_seq })
    }
}

#[cfg(test)]
mod tests;
