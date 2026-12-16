use std::collections::{VecDeque, hash_map::RandomState};
use std::hash::{BuildHasher, Hash};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};
use std::time::SystemTime;
use tokio::sync::OnceCell;

#[derive(Clone, PartialEq, Eq)]
pub struct Executable {
    path: PathBuf,
    modified: SystemTime,
    size: u64,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl Executable {
    #[must_use]
    pub fn read(path: &Path) -> Option<Self> {
        orbist_trace::skip!(
            "Executable::read is an internal helper of the driver runtime stamp with no externally visible transition of its own"
        );
        if !path.is_absolute() {
            return None;
        }
        let path = path.canonicalize().ok()?;
        let meta = path.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        let mut magic = [0; 4];
        std::fs::File::open(&path)
            .ok()?
            .read_exact(&mut magic)
            .ok()?;
        if magic != *b"\x7fELF"
            && !magic.starts_with(b"MZ")
            && !matches!(
                u32::from_be_bytes(magic),
                0xfeed_face
                    | 0xcefa_edfe
                    | 0xfeed_facf
                    | 0xcffa_edfe
                    | 0xcafe_babe
                    | 0xbeba_feca
                    | 0xcafe_babf
                    | 0xbfba_feca
            )
        {
            return None;
        }
        Some(Self {
            path,
            modified: meta.modified().ok()?,
            size: meta.len(),
            #[cfg(unix)]
            identity: {
                use std::os::unix::fs::MetadataExt;
                (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
            },
        })
    }
}

struct Entry<T> {
    binary: Executable,
    context: u64,
    result: Arc<OnceCell<T>>,
}

pub struct VersionCache<T>(Mutex<VecDeque<Entry<T>>>);

impl<T: Clone> VersionCache<T> {
    #[must_use]
    pub const fn empty() -> Self {
        orbist_trace::skip!(
            "VersionCache < T >::empty is an internal helper of the driver runtime stamp with no externally visible transition of its own"
        );
        Self(Mutex::new(VecDeque::new()))
    }

    pub async fn probe<E: Clone>(
        &self,
        resolve: impl Fn() -> Option<PathBuf>,
        context: impl Hash,
        changed: E,
        probe: impl Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        orbist_trace::skip!(
            "VersionCache < T >::probe is an internal helper of the driver runtime stamp with no externally visible transition of its own"
        );
        static SALT: LazyLock<RandomState> = LazyLock::new(RandomState::new);
        let context = SALT.hash_one(context);
        let fingerprint = || resolve().as_deref().and_then(Executable::read);
        let Some(binary) = fingerprint() else {
            return probe.await;
        };
        let slot = {
            let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(hit) = entries
                .iter()
                .find(|e| e.binary == binary && e.context == context)
            {
                hit.result.clone()
            } else {
                if entries.len() >= 32 {
                    entries.pop_front();
                }
                let result = Arc::new(OnceCell::new());
                entries.push_back(Entry {
                    binary: binary.clone(),
                    context,
                    result: result.clone(),
                });
                result
            }
        };
        let answer = slot
            .get_or_try_init(|| async {
                let value = probe.await?;
                if fingerprint().as_ref() == Some(&binary) {
                    Ok(value)
                } else {
                    Err(changed.clone())
                }
            })
            .await?;
        if fingerprint().as_ref() == Some(&binary) {
            Ok(answer.clone())
        } else {
            Err(changed)
        }
    }
}

enum SyncState<T> {
    Empty,
    Running,
    Ready(T),
}

struct SyncSlot<T> {
    state: Mutex<SyncState<T>>,
    ready: Condvar,
}

impl<T> SyncSlot<T> {
    fn new() -> Self {
        orbist_trace::skip!(
            "SyncSlot < T >::new only constructs a driver runtime stamp value with no transition to record"
        );
        Self {
            state: Mutex::new(SyncState::Empty),
            ready: Condvar::new(),
        }
    }
}

struct RunningGuard<'a, T> {
    slot: &'a SyncSlot<T>,
    active: bool,
}

impl<T> Drop for RunningGuard<'_, T> {
    fn drop(&mut self) {
        orbist_trace::skip!(
            "<RunningGuard < '_ , T > as Drop>::drop is a drop guard whose release is already covered by the traced owner that created it"
        );
        if self.active {
            let mut state = self
                .slot
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if matches!(*state, SyncState::Running) {
                *state = SyncState::Empty;
            }
            self.slot.ready.notify_all();
        }
    }
}

struct SyncEntry<T> {
    binary: Executable,
    context: u64,
    result: Arc<SyncSlot<T>>,
}

pub struct SyncVersionCache<T>(Mutex<VecDeque<SyncEntry<T>>>);

impl<T: Clone> SyncVersionCache<T> {
    #[must_use]
    pub const fn empty() -> Self {
        orbist_trace::skip!(
            "SyncVersionCache < T >::empty is an internal helper of the driver runtime stamp with no externally visible transition of its own"
        );
        Self(Mutex::new(VecDeque::new()))
    }

    pub fn probe<E: Clone>(
        &self,
        resolve: impl Fn() -> Option<PathBuf>,
        context: impl Hash,
        changed: E,
        probe: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        orbist_trace::skip!(
            "SyncVersionCache < T >::probe is an internal helper of the driver runtime stamp with no externally visible transition of its own"
        );
        static SALT: LazyLock<RandomState> = LazyLock::new(RandomState::new);
        let context = SALT.hash_one(context);
        let fingerprint = || resolve().as_deref().and_then(Executable::read);
        let Some(binary) = fingerprint() else {
            return probe();
        };
        let slot = {
            let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(hit) = entries
                .iter()
                .find(|e| e.binary == binary && e.context == context)
            {
                hit.result.clone()
            } else {
                if entries.len() >= 32 {
                    entries.pop_front();
                }
                let result = Arc::new(SyncSlot::new());
                entries.push_back(SyncEntry {
                    binary: binary.clone(),
                    context,
                    result: result.clone(),
                });
                result
            }
        };
        let answer = loop {
            let mut state = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
            match &*state {
                SyncState::Ready(value) => break value.clone(),
                SyncState::Running => {
                    let _guard = slot
                        .ready
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                SyncState::Empty => {
                    *state = SyncState::Running;
                    drop(state);
                    let mut guard = RunningGuard {
                        slot: &slot,
                        active: true,
                    };
                    let value = probe()?;
                    if fingerprint().as_ref() != Some(&binary) {
                        return Err(changed);
                    }
                    let mut state = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
                    *state = SyncState::Ready(value.clone());
                    guard.active = false;
                    slot.ready.notify_all();
                    break value;
                }
            }
        };
        if fingerprint().as_ref() == Some(&binary) {
            Ok(answer)
        } else {
            Err(changed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn replacement_during_probe_fails_closed_and_does_not_poison_the_retry()
    -> std::io::Result<()> {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("orbist-probe-async-{}", std::process::id()));
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        let mut file = std::fs::File::create_new(&path)?;
        file.write_all(b"\x7fELFold")?;
        file.flush()?;
        let resolve = || Some(path.clone());
        let cache = VersionCache::empty();
        let changed = cache
            .probe(resolve, (), std::io::ErrorKind::InvalidData, async {
                file.write_all(b" new version").map_err(|err| err.kind())?;
                Ok(1)
            })
            .await;
        assert_eq!(changed, Err(std::io::ErrorKind::InvalidData));
        assert_eq!(cache.probe(resolve, (), (), async { Ok(2) }).await, Ok(2));
        assert_eq!(cache.probe(resolve, (), (), async { Ok(3) }).await, Ok(2));
        assert_eq!(cache.probe(resolve, 1, (), async { Ok(4) }).await, Ok(4));
        drop(file);
        std::fs::remove_file(path)
    }

    #[tokio::test]
    async fn concurrent_starts_share_success_after_failed_probe() -> std::io::Result<()> {
        let path = std::env::current_exe()?;
        let resolve = || Some(path.clone());
        let cache = VersionCache::empty();
        assert_eq!(
            cache.probe(resolve, (), (), async { Err(()) }).await,
            Err(())
        );
        let probe = || async {
            tokio::task::yield_now().await;
            Ok(42)
        };
        let (first, second) = tokio::join!(
            biased;
            cache.probe(resolve, (), (), probe()),
            cache.probe(resolve, (), (), async { Ok(43) }),
        );
        assert_eq!((first, second), (Ok(42), Ok(42)));
        Ok(())
    }

    #[test]
    fn sync_replacement_during_probe_fails_closed_and_does_not_poison_retry() -> std::io::Result<()>
    {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("orbist-probe-sync-{}", std::process::id()));
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        let mut file = std::fs::File::create_new(&path)?;
        file.write_all(b"\x7fELFold")?;
        file.flush()?;
        let resolve = || Some(path.clone());
        let cache = SyncVersionCache::empty();
        let changed = cache.probe(resolve, (), std::io::ErrorKind::InvalidData, || {
            file.write_all(b" new version").map_err(|err| err.kind())?;
            Ok(1)
        });
        assert_eq!(changed, Err(std::io::ErrorKind::InvalidData));
        assert_eq!(cache.probe(resolve, (), (), || Err(())), Err(()));
        assert_eq!(cache.probe(resolve, (), (), || Ok(2)), Ok(2));
        assert_eq!(cache.probe(resolve, (), (), || Ok(3)), Ok(2));
        assert_eq!(cache.probe(resolve, 1, (), || Ok(4)), Ok(4));
        drop(file);
        std::fs::remove_file(path)
    }

    #[test]
    fn sync_scripts_are_never_cached() -> std::io::Result<()> {
        let path = std::env::temp_dir().join(format!("orbist-probe-script-{}", std::process::id()));
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        std::fs::write(&path, b"#!/bin/sh\necho 1.0\n")?;
        let resolve = || Some(path.clone());
        let cache = SyncVersionCache::empty();
        assert_eq!(cache.probe(resolve, (), (), || Ok(1)), Ok(1));
        assert_eq!(cache.probe(resolve, (), (), || Ok(2)), Ok(2));
        std::fs::remove_file(path)
    }
}
