use std::collections::{VecDeque, hash_map::RandomState};
use std::hash::{BuildHasher, Hash};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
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
    pub fn read(path: &Path) -> Option<Self> {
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
    pub const fn empty() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }

    pub async fn probe<E: Clone>(
        &self,
        resolve: impl Fn() -> Option<PathBuf>,
        context: impl Hash,
        changed: E,
        probe: impl Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        static SALT: LazyLock<RandomState> = LazyLock::new(RandomState::new);
        let context = SALT.hash_one(context);
        let fingerprint = || resolve().as_deref().and_then(Executable::read);
        let Some(binary) = fingerprint() else {
            return probe.await;
        };
        let slot = {
            let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn replacement_during_probe_fails_closed_and_does_not_poison_the_retry()
    -> std::io::Result<()> {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("orbist-probe-{}", std::process::id()));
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
}
