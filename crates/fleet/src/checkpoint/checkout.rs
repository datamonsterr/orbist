//! Cross-process turn and restore admission. Keep leases outside the checkout:
//! recovery can replace the entire directory, including its Git metadata.
//!
//! Each lease is an empty `<id>.lease` file that the owner keeps shared-locked
//! plus a `<id>.meta` sidecar describing it. Scanners never read the locked
//! file, because on Windows a locked range is unreadable. Process exit releases
//! the lock, and the next admission reclaims the unlocked pair.
//!
//! The registry lives in `$ORBIST_CHECKOUT_LEASES` when set, else in
//! `~/.orbist/checkout-leases`. When neither is usable the guard degrades to an
//! in-process registry: it still stops this process from racing itself, it
//! cannot see other processes, and [`Reservation::degraded`] says so.
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use super::CheckpointError;

/// Names the directory that holds the lease registry.
pub const LEASES_ENV: &str = "ORBIST_CHECKOUT_LEASES";
/// How long a turn waits for a restore before it gives up.
pub const TURN_WAIT: Duration = Duration::from_secs(60);
const GATE_WAIT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(25);
const VERSION: u32 = 1;
const CASE_INSENSITIVE: bool = cfg!(any(target_os = "macos", windows));
const ORPHAN: &str = "another restore";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error(
    "Checkout in use by {runs:?}. Wait for completion or rewind the conversation without restoring files."
)]
pub struct CheckoutBusy {
    pub runs: Vec<String>,
    pub alternative: Alternative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alternative {
    RewindConversationOnly,
}

/// How a waiting turn gives up.
#[derive(Debug, Clone, Copy)]
pub struct Wait<'a> {
    pub timeout: Duration,
    pub stop: Option<&'a AtomicBool>,
}

impl Default for Wait<'_> {
    fn default() -> Self {
        Self {
            timeout: TURN_WAIT,
            stop: None,
        }
    }
}

/// Every field defaults so an older or newer record still parses.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Lease {
    version: u32,
    /// The directory the holder works in or restores.
    path: PathBuf,
    /// The checkout the holder can change: `path`, or the repository around it.
    root: PathBuf,
    run: Option<String>,
}

impl Lease {
    fn usable(&self) -> bool {
        !self.path.as_os_str().is_empty() && !self.root.as_os_str().is_empty()
    }
}

static CONFIGURED: OnceLock<PathBuf> = OnceLock::new();

/// Point the registry at a directory for this process. The first call wins and
/// it takes precedence over [`LEASES_ENV`]. Returns whether it took effect.
pub fn configure(directory: PathBuf) -> bool {
    CONFIGURED.set(directory).is_ok()
}

fn canonical(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    for parent in absolute.ancestors() {
        match parent.canonicalize() {
            Ok(root) => {
                let suffix = absolute.strip_prefix(parent).map_err(io::Error::other)?;
                if suffix
                    .components()
                    .any(|part| part == std::path::Component::ParentDir)
                {
                    return Err(io::Error::from(io::ErrorKind::InvalidInput));
                }
                return Ok(root.join(suffix));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::from(io::ErrorKind::NotFound))
}

/// The repository whose working tree contains `path`. The walk never leaves
/// `home`: a dotfiles repository there must not swallow unrelated folders.
fn checkout(path: &Path, home: Option<&Path>) -> io::Result<PathBuf> {
    // A linked worktree has a .git file and its own checkout, even when nested.
    for parent in path.ancestors() {
        if parent != path && home.is_some_and(|home| same(parent, home, CASE_INSENSITIVE)) {
            break;
        }
        if parent.join(".git").try_exists()? {
            return Ok(parent.to_owned());
        }
    }
    Ok(path.to_owned())
}

fn fold(path: &Path, insensitive: bool) -> PathBuf {
    if insensitive {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    } else {
        path.to_owned()
    }
}

fn same(left: &Path, right: &Path, insensitive: bool) -> bool {
    fold(left, insensitive) == fold(right, insensitive)
}

fn within(outer: &Path, inner: &Path, insensitive: bool) -> bool {
    fold(inner, insensitive).starts_with(fold(outer, insensitive))
}

/// Two holders overlap when either can change the other's directory. A turn
/// never conflicts with another turn.
fn conflicts(target: &Lease, active: &Lease, insensitive: bool) -> bool {
    (target.run.is_none() || active.run.is_none())
        && (within(&target.root, &active.path, insensitive)
            || within(&active.root, &target.path, insensitive))
}

fn home() -> Option<PathBuf> {
    std::env::home_dir().and_then(|home| home.canonicalize().ok())
}

enum Registry {
    Files(PathBuf),
    Memory { reason: String },
}

type Leases = Vec<(u64, Lease)>;

static MEMORY: Mutex<Leases> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

fn memory() -> MutexGuard<'static, Leases> {
    MEMORY.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Registry {
    fn ambient() -> Self {
        match directory().and_then(|directory| {
            prepare(&directory)?;
            Ok(directory)
        }) {
            Ok(directory) => Self::Files(directory),
            Err(error) => Self::Memory {
                reason: format!(
                    "Checkout leases are unavailable ({error}). Only this process is guarded."
                ),
            },
        }
    }

    fn gate(&self, until: Instant) -> io::Result<Gate> {
        match self {
            Self::Files(root) => {
                let file = open(&root.join("admission"))?;
                loop {
                    match file.try_lock() {
                        Ok(()) => {
                            return Ok(Gate::Files {
                                _lock: file,
                                root: root.clone(),
                            });
                        }
                        Err(TryLockError::WouldBlock) if Instant::now() < until => {
                            thread::sleep(POLL);
                        }
                        Err(TryLockError::WouldBlock) => {
                            return Err(io::Error::from(io::ErrorKind::WouldBlock));
                        }
                        Err(TryLockError::Error(error)) => return Err(error),
                    }
                }
            }
            Self::Memory { .. } => Ok(Gate::Memory(memory())),
        }
    }

    fn degraded(&self) -> Option<String> {
        match self {
            Self::Files(_) => None,
            Self::Memory { reason } => Some(reason.clone()),
        }
    }
}

fn directory() -> io::Result<PathBuf> {
    resolve(
        CONFIGURED.get().map(PathBuf::as_path),
        std::env::var_os(LEASES_ENV),
        std::env::home_dir(),
    )
}

/// Configuration beats the environment, which beats the home default.
fn resolve(
    configured: Option<&Path>,
    environment: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> io::Result<PathBuf> {
    if let Some(directory) = configured {
        return Ok(directory.to_owned());
    }
    if let Some(directory) = environment.filter(|value| !value.is_empty()) {
        return Ok(directory.into());
    }
    home.map(|home| home.join(".orbist/checkout-leases"))
        .ok_or_else(|| io::Error::other("no home directory"))
}

fn prepare(root: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(root)?;
    open(&root.join("admission")).map(drop)
}

fn open(path: &Path) -> io::Result<File> {
    File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

enum Gate {
    Files { _lock: File, root: PathBuf },
    Memory(MutexGuard<'static, Leases>),
}

impl Gate {
    /// Live leases. Unlocked leases are reclaimed. A live lease that cannot be
    /// read is skipped: one foreign or future record must not stop every launch.
    fn active(&mut self) -> io::Result<Vec<Lease>> {
        match self {
            Self::Memory(held) => Ok(held.iter().map(|(_, lease)| lease.clone()).collect()),
            Self::Files { root, .. } => scan(root),
        }
    }

    fn admit(mut self, lease: &Lease) -> io::Result<Held> {
        match &mut self {
            Self::Memory(held) => {
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                held.push((id, lease.clone()));
                Ok(Held::Memory(id))
            }
            Self::Files { root, .. } => {
                let id = orbist_remote::handoff::generate_handoff_id().map_err(io::Error::other)?;
                let owner = File::create_new(root.join(format!("{id}.lease")))?;
                // Probing needs the gate, which this call holds, so no one sees an unlocked lease.
                owner.lock_shared()?;
                let staged = root.join(format!("{id}.tmp"));
                fs::write(&staged, serde_json::to_vec(lease)?)?;
                fs::rename(staged, root.join(format!("{id}.meta")))?;
                Ok(Held::File { _owner: owner })
            }
        }
    }
}

fn scan(root: &Path) -> io::Result<Vec<Lease>> {
    let mut witnessed = BTreeSet::new();
    let mut sidecars = Vec::new();
    let mut live = Vec::new();
    for item in fs::read_dir(root)? {
        let Ok(item) = item else { continue };
        let path = item.path();
        let Some(stem) = path.file_stem().and_then(OsStr::to_str).map(str::to_owned) else {
            continue;
        };
        match path.extension().and_then(OsStr::to_str) {
            Some("lease") => {
                let Ok(owner) = File::options().read(true).write(true).open(&path) else {
                    continue;
                };
                // Any probe failure means the file is locked, or at least not ours to reclaim.
                if owner.try_lock().is_ok() {
                    drop(owner);
                    drop(fs::remove_file(&path));
                    continue;
                }
                let lease = fs::read(root.join(format!("{stem}.meta")))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<Lease>(&bytes).ok())
                    .filter(Lease::usable);
                witnessed.insert(stem);
                live.extend(lease);
            }
            Some("meta" | "tmp") => sidecars.push(path),
            _ => {}
        }
    }
    // The gate is held, so a sidecar without a live lease is garbage.
    for path in sidecars {
        let stem = path.file_stem().and_then(OsStr::to_str).unwrap_or_default();
        if !witnessed.contains(stem) {
            drop(fs::remove_file(path));
        }
    }
    Ok(live)
}

enum Held {
    File { _owner: File },
    Memory(u64),
}

/// A live shared lock witnesses ownership. Process exit releases it even if the
/// lease was only partly written. The next admission reclaims unlocked records.
#[must_use]
pub struct Reservation {
    held: Held,
    degraded: Option<String>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Held::Memory(id) = self.held {
            memory().retain(|(held, _)| *held != id);
        }
    }
}

impl Reservation {
    /// Admit a run's turn, waiting up to [`TURN_WAIT`] for a restore to finish.
    pub fn turn(directory: &Path, run: &str) -> io::Result<Self> {
        Self::turn_waiting(directory, run, &Wait::default())
    }

    /// Admit a run's turn. A waiting turn polls until the deadline, returns
    /// `Interrupted` once `stop` is set and `WouldBlock` when time runs out.
    pub fn turn_waiting(directory: &Path, run: &str, wait: &Wait<'_>) -> io::Result<Self> {
        let request = Request {
            run: Some(run),
            walk: false,
            except: None,
        };
        match acquire(
            &Registry::ambient(),
            home().as_deref(),
            directory,
            &request,
            wait,
        )? {
            Ok(lease) => Ok(lease),
            Err(busy) => Err(io::Error::new(io::ErrorKind::WouldBlock, busy)),
        }
    }

    /// Admit a file restore or branch switch in the checkout around `directory`.
    /// Leases held by `except_run` do not count: a run may rewind its own
    /// conversation while it waits for the user.
    pub fn restore(directory: &Path, except_run: Option<&str>) -> Result<Self, CheckpointError> {
        Self::reserve(directory, true, except_run)
    }

    /// Admit a restore into a directory that does not belong to any checkout yet.
    pub fn tree(directory: &Path, except_run: Option<&str>) -> Result<Self, CheckpointError> {
        Self::reserve(directory, false, except_run)
    }

    fn reserve(
        directory: &Path,
        walk: bool,
        except: Option<&str>,
    ) -> Result<Self, CheckpointError> {
        let request = Request {
            run: None,
            walk,
            except,
        };
        acquire(
            &Registry::ambient(),
            home().as_deref(),
            directory,
            &request,
            &Wait::default(),
        )?
        .map_err(Into::into)
    }

    /// Why this reservation guards only the current process, if it does.
    #[must_use]
    pub fn degraded(&self) -> Option<&str> {
        self.degraded.as_deref()
    }
}

struct Request<'a> {
    run: Option<&'a str>,
    /// Resolve the surrounding repository instead of using the directory alone.
    walk: bool,
    except: Option<&'a str>,
}

fn acquire(
    registry: &Registry,
    home: Option<&Path>,
    directory: &Path,
    request: &Request<'_>,
    wait: &Wait<'_>,
) -> io::Result<Result<Reservation, CheckoutBusy>> {
    let deadline = Instant::now() + wait.timeout;
    loop {
        // Re-resolve after waiting: the restore can create a new worktree.
        let mut gate = registry.gate(deadline.max(Instant::now() + GATE_WAIT))?;
        let path = canonical(directory)?;
        let root = if request.walk {
            checkout(&path, home)?
        } else {
            path.clone()
        };
        let lease = Lease {
            version: VERSION,
            path,
            root,
            run: request.run.map(str::to_owned),
        };
        let mut busy: Vec<String> = gate
            .active()?
            .iter()
            .filter(|active| {
                request
                    .except
                    .is_none_or(|run| active.run.as_deref() != Some(run))
                    && conflicts(&lease, active, CASE_INSENSITIVE)
            })
            .map(|active| active.run.clone().unwrap_or_else(|| ORPHAN.into()))
            .collect();
        if busy.is_empty() {
            return Ok(Ok(Reservation {
                held: gate.admit(&lease)?,
                degraded: registry.degraded(),
            }));
        }
        drop(gate);
        busy.sort();
        busy.dedup();
        let busy = CheckoutBusy {
            runs: busy,
            alternative: Alternative::RewindConversationOnly,
        };
        // Only turns wait: a restore reports the busy runs at once.
        if request.run.is_none() {
            return Ok(Err(busy));
        }
        if wait.stop.is_some_and(|stop| stop.load(Ordering::SeqCst)) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        if Instant::now() >= deadline {
            return Ok(Err(busy));
        }
        thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lease(path: &str, root: &str, run: Option<&str>) -> Lease {
        Lease {
            version: VERSION,
            path: path.into(),
            root: root.into(),
            run: run.map(str::to_owned),
        }
    }

    #[test]
    fn overlap_is_bidirectional_and_only_involves_restores() {
        let turn = lease("/w/repo/sub", "/w/repo/sub", Some("task"));
        let parent = lease("/w/repo", "/w/repo", None);
        assert!(conflicts(&parent, &turn, false));
        assert!(conflicts(&turn, &parent, false));
        // A restore inside a repository changes the whole checkout around it.
        let inner = lease("/w/repo/other", "/w/repo", None);
        assert!(conflicts(&inner, &turn, false));
        assert!(conflicts(&turn, &inner, false));
        assert!(!conflicts(&turn, &turn, false));
        let sibling = lease("/w/elsewhere", "/w/elsewhere", None);
        assert!(!conflicts(&sibling, &turn, false));
        let neighbour = lease("/w/repo2", "/w/repo2", None);
        assert!(!conflicts(&neighbour, &lease("/w/repo", "/w/repo", Some("t")), false));
        assert!(conflicts(&parent, &parent, false));
    }

    #[test]
    fn case_folds_where_the_filesystem_does() {
        let turn = lease("/W/Repo/Sub", "/W/Repo/Sub", Some("task"));
        let restore = lease("/w/repo", "/w/repo", None);
        assert!(conflicts(&restore, &turn, true));
        assert!(!conflicts(&restore, &turn, false));
    }

    #[test]
    fn the_checkout_walk_stops_at_home() {
        let scratch = tempdir("walk");
        let home = scratch.join("home");
        let workspace = home.join("plain/project");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir(home.join(".git")).unwrap();
        assert_eq!(checkout(&workspace, Some(&home)).unwrap(), workspace);
        // A real repository inside home still resolves to its own root.
        let repo = home.join("code/repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(repo.join("src")).unwrap();
        assert_eq!(checkout(&repo.join("src"), Some(&home)).unwrap(), repo);
        // Working directly in a dotfiles home is the home checkout.
        assert_eq!(checkout(&home, Some(&home)).unwrap(), home);
        // Without a home there is no boundary and the old walk applies.
        assert_eq!(checkout(&workspace, None).unwrap(), home);
    }

    fn tempdir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "orbist-checkout-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        path.canonicalize().unwrap()
    }

    fn admit(
        registry: &Registry,
        directory: &Path,
        run: Option<&str>,
    ) -> Result<Reservation, CheckoutBusy> {
        let wait = Wait {
            timeout: Duration::ZERO,
            stop: None,
        };
        let request = Request {
            run,
            walk: run.is_none(),
            except: None,
        };
        acquire(registry, None, directory, &request, &wait).unwrap()
    }

    fn files(root: &Path) -> (Registry, PathBuf) {
        let leases = root.join("leases");
        prepare(&leases).unwrap();
        (Registry::Files(leases.clone()), leases)
    }

    #[test]
    fn an_unreadable_or_foreign_lease_does_not_block_admission() {
        let root = tempdir("foreign");
        let (registry, leases) = files(&root);
        let work = root.join("work");
        fs::create_dir(&work).unwrap();
        let held = admit(&registry, &work, Some("one")).unwrap();
        // A live lease with garbage metadata, a foreign lease, a future schema
        // and an orphaned sidecar all get skipped.
        let live = fs::read_dir(&leases)
            .unwrap()
            .flatten()
            .find(|entry| entry.path().extension().is_some_and(|ext| ext == "meta"))
            .unwrap()
            .path();
        fs::write(&live, b"{ not json").unwrap();
        let foreign = File::create(leases.join("foreign.lease")).unwrap();
        foreign.lock_shared().unwrap();
        let future = File::create(leases.join("future.lease")).unwrap();
        future.lock_shared().unwrap();
        fs::write(
            leases.join("future.meta"),
            br#"{"version":9,"path":"/elsewhere","root":"/elsewhere","run":"later","extra":[1]}"#,
        )
        .unwrap();
        fs::write(leases.join("orphan.meta"), b"{}").unwrap();
        let second = admit(&registry, &work, Some("two")).unwrap();
        assert!(!leases.join("orphan.meta").exists());
        // The future record still parses and guards its own path.
        let busy = admit(&registry, Path::new("/"), None).err().unwrap();
        assert!(busy.runs.contains(&"later".to_owned()), "{busy:?}");
        drop((held, second, foreign, future));
    }

    #[test]
    fn a_live_lease_is_read_from_its_sidecar_and_reclaimed_on_release() {
        let root = tempdir("scan");
        let (registry, leases) = files(&root);
        let work = root.join("work");
        fs::create_dir(&work).unwrap();
        let held = admit(&registry, &work, None).unwrap();
        let live = scan(&leases).unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].path, work);
        drop(held);
        assert!(scan(&leases).unwrap().is_empty());
        assert_eq!(
            fs::read_dir(&leases).unwrap().flatten().count(),
            1,
            "only the gate file remains"
        );
    }

    #[test]
    fn the_registry_directory_follows_configuration_then_environment_then_home() {
        let home = Some(PathBuf::from("/home/me"));
        let env = || Some("/lease/env".into());
        assert_eq!(
            resolve(Some(Path::new("/set")), env(), home.clone()).unwrap(),
            Path::new("/set")
        );
        assert_eq!(
            resolve(None, env(), home.clone()).unwrap(),
            Path::new("/lease/env")
        );
        assert_eq!(
            resolve(None, Some("".into()), home).unwrap(),
            Path::new("/home/me/.orbist/checkout-leases")
        );
        // A missing home is an error the registry turns into a degraded guard.
        assert!(resolve(None, None, None).is_err());
    }

    #[test]
    fn an_unusable_directory_degrades_instead_of_failing_the_launch() {
        let root = tempdir("unwritable");
        let blocker = root.join("file");
        fs::write(&blocker, b"x").unwrap();
        // A file where the directory should be cannot become the registry.
        assert!(prepare(&blocker.join("leases")).is_err());
        let registry = match prepare(&blocker.join("leases")) {
            Ok(()) => unreachable!(),
            Err(error) => Registry::Memory {
                reason: error.to_string(),
            },
        };
        let work = root.join("work");
        fs::create_dir(&work).unwrap();
        let turn = admit(&registry, &work, Some("one")).unwrap();
        assert!(turn.degraded().is_some());
    }

    #[test]
    fn without_a_registry_the_guard_degrades_to_this_process() {
        let root = tempdir("degraded");
        let registry = Registry::Memory {
            reason: "no home".into(),
        };
        let work = root.join("work");
        fs::create_dir(&work).unwrap();
        let turn = admit(&registry, &work, Some("one")).unwrap();
        assert_eq!(turn.degraded(), Some("no home"));
        let busy = admit(&registry, &root, None).err().unwrap();
        assert_eq!(busy.runs, ["one"]);
        drop(turn);
        assert!(admit(&registry, &root, None).is_ok());
    }

    #[test]
    fn a_stopped_waiter_gives_up_before_the_deadline() {
        let root = tempdir("stop");
        let registry = Registry::Memory {
            reason: String::new(),
        };
        let work = root.join("work");
        fs::create_dir(&work).unwrap();
        let _restore = admit(&registry, &work, None).unwrap();
        let stop = AtomicBool::new(true);
        let request = Request {
            run: Some("t"),
            walk: false,
            except: None,
        };
        let wait = Wait {
            timeout: Duration::from_secs(30),
            stop: Some(&stop),
        };
        let started = Instant::now();
        let error = acquire(&registry, None, &work, &request, &wait)
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(started.elapsed() < Duration::from_secs(5));
        let wait = Wait {
            timeout: Duration::from_millis(60),
            stop: None,
        };
        let busy = acquire(&registry, None, &work, &request, &wait)
            .unwrap()
            .err()
            .unwrap();
        assert_eq!(busy.runs, [ORPHAN]);
    }
}
