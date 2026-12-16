use std::{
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

pub const LEASES_ENV: &str = "ORBIST_CHECKOUT_LEASES";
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

#[derive(Debug, Clone, Copy)]
pub struct Wait<'a> {
    pub timeout: Duration,
    pub stop: Option<&'a AtomicBool>,
}

impl Default for Wait<'_> {
    fn default() -> Self {
        orbist_trace::skip!("Pure default wait settings");
        Self {
            timeout: TURN_WAIT,
            stop: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Lease {
    version: u32,
    path: PathBuf,
    run: Option<String>,
}

impl Lease {
    fn usable(&self) -> bool {
        orbist_trace::skip!("Pure lease path predicate");
        self.path.is_absolute()
    }
}

static CONFIGURED: OnceLock<PathBuf> = OnceLock::new();

pub fn configure(directory: PathBuf) -> bool {
    orbist_trace::event!("checkout.leases_configured");
    CONFIGURED.set(directory).is_ok()
}

fn canonical(path: &Path) -> io::Result<PathBuf> {
    orbist_trace::skip!("Pure path canonicalisation");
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

fn overlaps(left: &Path, right: &Path) -> bool {
    orbist_trace::skip!("Pure path overlap predicate");
    left.starts_with(right) || right.starts_with(left)
}

fn conflicts(target: &Lease, active: &Lease, insensitive: bool) -> bool {
    orbist_trace::skip!("Pure lease conflict predicate; acquire records the refusal");
    if target.run.is_some() && active.run.is_some() {
        return false;
    }
    if insensitive {
        let fold = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
        overlaps(&fold(&target.path), &fold(&active.path))
    } else {
        overlaps(&target.path, &active.path)
    }
}

impl Wait<'_> {
    fn check_stop(self) -> io::Result<()> {
        orbist_trace::skip!("Frequent stop flag poll inside the lease wait loop");
        if self.stop.is_some_and(|stop| stop.load(Ordering::SeqCst)) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        Ok(())
    }

    fn pause(self, until: Instant) -> io::Result<()> {
        orbist_trace::skip!("Frequent sleep step inside the lease wait loop");
        self.check_stop()?;
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        thread::sleep(POLL.min(remaining));
        self.check_stop()?;
        if Instant::now() >= until {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    }
}

enum Registry {
    Files(PathBuf),
    Memory { reason: String },
}

type Leases = Vec<(u64, Lease)>;

static MEMORY: Mutex<Leases> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

fn memory() -> MutexGuard<'static, Leases> {
    orbist_trace::skip!("Pure in-memory lease table accessor");
    MEMORY.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Registry {
    fn ambient() -> Self {
        orbist_trace::skip!("Pure registry selection from the resolved directory");
        directory().map_or_else(
            |error| Self::Memory {
                reason: error.to_string(),
            },
            Self::Files,
        )
    }

    fn gate(&self, until: Instant, wait: Wait<'_>) -> io::Result<(File, &Path, Vec<Lease>)> {
        orbist_trace::skip!("Admission gate polling inside acquire; acquire records the outcome");
        let root = match self {
            Self::Memory { reason } => return Err(io::Error::other(reason.clone())),
            Self::Files(root) => root,
        };
        prepare(root)?;
        let gate = open(&root.join("admission"))?;
        loop {
            wait.check_stop()?;
            match gate.try_lock() {
                Ok(()) => return Ok((gate, root, scan(root)?)),
                Err(TryLockError::WouldBlock) => wait.pause(until)?,
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
    }
}

fn directory() -> io::Result<PathBuf> {
    orbist_trace::skip!("Pure lease directory resolution");
    resolve(
        CONFIGURED.get().map(PathBuf::as_path),
        std::env::var_os(LEASES_ENV),
        home_directory(),
    )
}

fn home_directory() -> Option<PathBuf> {
    orbist_trace::skip!("Reads the home directory environment value; the value is not traced");
    #[cfg(unix)]
    {
        std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
    }
    #[cfg(not(unix))]
    std::env::home_dir()
}

fn resolve(
    configured: Option<&Path>,
    environment: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> io::Result<PathBuf> {
    orbist_trace::skip!("Pure lease directory precedence selection");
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
    orbist_trace::skip!("Creates the lease directory with private permissions");
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(root)
}

fn open(path: &Path) -> io::Result<File> {
    orbist_trace::skip!("Opens the admission lock file");
    File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

fn publish(root: &Path, lease: &Lease) -> io::Result<(File, PathBuf)> {
    orbist_trace::event!("checkout.lease_published", "run": lease.run);
    let id = orbist_remote::handoff::generate_handoff_id().map_err(io::Error::other)?;
    let path = root.join(format!("{id}.lease"));
    let owner = File::create_new(&path)?;
    owner.try_lock_shared()?;
    fs::write(path.with_extension("meta"), serde_json::to_vec(lease)?)?;
    Ok((owner, path))
}

fn scan(root: &Path) -> io::Result<Vec<Lease>> {
    orbist_trace::skip!("Scans lease files while the gate is held; acquire records the outcome");
    let mut live = Vec::new();
    for item in fs::read_dir(root)? {
        let path = item?.path();
        if path.extension().is_none_or(|ext| ext != "lease") {
            continue;
        }
        if let Ok(owner) = File::options().read(true).write(true).open(&path)
            && owner.try_lock().is_ok()
        {
            drop(owner);
            drop(fs::remove_file(path.with_extension("meta")));
            drop(fs::remove_file(path));
            continue;
        }
        if let Ok(bytes) = fs::read(path.with_extension("meta"))
            && let Ok(lease) = serde_json::from_slice::<Lease>(&bytes)
            && lease.usable()
        {
            live.push(lease);
        }
    }
    Ok(live)
}

#[must_use]
pub struct Reservation {
    id: u64,
    owner: Option<(File, PathBuf)>,
    degraded: Option<String>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        orbist_trace::event!("checkout.released");
        memory().retain(|(id, _)| *id != self.id);
        if let Some((_, lease)) = &self.owner {
            drop(fs::remove_file(lease.with_extension("meta")));
            drop(fs::remove_file(lease));
        }
    }
}

impl Reservation {
    pub fn turn(directory: &Path, run: &str) -> io::Result<Self> {
        orbist_trace::skip!("Delegates to turn_waiting, which records the request");
        Self::turn_waiting(directory, run, &Wait::default())
    }

    pub fn turn_waiting(directory: &Path, run: &str, wait: &Wait<'_>) -> io::Result<Self> {
        orbist_trace::event!("checkout.turn_requested", "run": run);
        if run.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "missing run ID",
            ));
        }
        acquire(&Registry::ambient(), directory, Some(run), None, *wait)?
            .map_err(|busy| io::Error::new(io::ErrorKind::WouldBlock, busy))
    }

    pub fn restore(directory: &Path, except_run: Option<&str>) -> Result<Self, CheckpointError> {
        orbist_trace::event!("checkout.restore_requested", "except_run": except_run);
        let wait = Wait {
            timeout: GATE_WAIT,
            stop: None,
        };
        acquire(&Registry::ambient(), directory, None, except_run, wait)?.map_err(Into::into)
    }

    pub fn tree(directory: &Path, except_run: Option<&str>) -> Result<Self, CheckpointError> {
        orbist_trace::skip!("Delegates to restore, which records the request");
        Self::restore(directory, except_run)
    }

    #[must_use]
    pub fn degraded(&self) -> Option<&str> {
        orbist_trace::skip!("Read-only degraded reason accessor");
        self.degraded.as_deref()
    }
}

fn acquire(
    registry: &Registry,
    directory: &Path,
    run: Option<&str>,
    except: Option<&str>,
    wait: Wait<'_>,
) -> io::Result<Result<Reservation, CheckoutBusy>> {
    orbist_trace::event!("checkout.acquire", "run": run, "except": except);
    let until = Instant::now()
        .checked_add(wait.timeout)
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    loop {
        wait.check_stop()?;
        let mut degraded = None;
        let (gate, active) = match registry.gate(until, wait) {
            Ok((gate, root, leases)) => (Some((gate, root)), leases),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) =>
            {
                return Err(error);
            }
            Err(error) => {
                degraded = Some(error.to_string());
                (None, Vec::new())
            }
        };
        let lease = Lease {
            version: VERSION,
            path: canonical(directory)?,
            run: run.map(str::to_owned),
        };
        wait.check_stop()?;
        let mut local = memory();
        let mut busy: Vec<String> = active
            .iter()
            .chain(local.iter().map(|(_, held)| held))
            .filter(|held| {
                except.is_none_or(|id| held.run.as_deref() != Some(id))
                    && conflicts(&lease, held, CASE_INSENSITIVE)
            })
            .map(|held| held.run.clone().unwrap_or_else(|| ORPHAN.into()))
            .collect();
        if busy.is_empty() {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            local.push((id, lease.clone()));
            drop(local);
            let owner = gate
                .as_ref()
                .and_then(|(_, root)| match publish(root, &lease) {
                    Ok(file) => Some(file),
                    Err(error) => {
                        degraded = Some(error.to_string());
                        None
                    }
                });
            let reservation = Reservation {
                id,
                owner,
                degraded: degraded.map(|reason| {
                    format!(
                        "Checkout leases are unavailable ({reason}). Only this process is guarded."
                    )
                }),
            };
            wait.check_stop()?;
            if let Some(reason) = reservation.degraded() {
                use std::io::Write;
                drop(writeln!(io::stderr(), "{reason}"));
            }
            return Ok(Ok(reservation));
        }
        drop(local);
        drop(gate);
        if run.is_none() || Instant::now() >= until {
            busy.sort();
            busy.dedup();
            return Ok(Err(CheckoutBusy {
                runs: busy,
                alternative: Alternative::RewindConversationOnly,
            }));
        }
        wait.pause(until)?;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn overlap_is_bidirectional_and_only_involves_restores() {
        let lease = |path: &str, run| Lease {
            version: VERSION,
            path: path.into(),
            run,
        };
        let turn = lease("/w/repo/sub", Some("task".into()));
        let parent = lease("/w/repo", None);
        assert!(conflicts(&parent, &turn, false));
        assert!(conflicts(&turn, &parent, false));
        assert!(!conflicts(&turn, &turn, false));
        assert!(!conflicts(&lease("/w/repo2", None), &turn, false));
        assert!(conflicts(&parent, &parent, false));
    }

    #[test]
    fn case_folds_missing_suffixes_where_the_filesystem_does() {
        let root = tempdir("case");
        let turn = Lease {
            path: canonical(&root.join("Repo/Sub")).unwrap(),
            run: Some("task".into()),
            ..Lease::default()
        };
        let restore = Lease {
            path: canonical(&root.join("repo")).unwrap(),
            ..Lease::default()
        };
        assert!(conflicts(&restore, &turn, true));
        assert!(!conflicts(&restore, &turn, false));
        assert_eq!(
            conflicts(&turn, &restore, CASE_INSENSITIVE),
            CASE_INSENSITIVE
        );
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
        acquire(registry, directory, run, None, wait).unwrap()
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
        let live = fs::read_dir(&leases)
            .unwrap()
            .flatten()
            .find(|entry| entry.path().extension().is_some_and(|ext| ext == "meta"))
            .unwrap()
            .path();
        fs::write(&live, b"{ not json").unwrap();
        let foreign = File::create_new(leases.join("foreign.lease")).unwrap();
        foreign.lock().unwrap();
        let future = File::create_new(leases.join("future.lease")).unwrap();
        future.lock().unwrap();
        let elsewhere = root.join("elsewhere");
        fs::write(
            leases.join("future.meta"),
            serde_json::json!({"version":9,"path":elsewhere,"run":"later","extra":[1]}).to_string(),
        )
        .unwrap();
        let second = admit(&registry, &work, Some("two")).unwrap();
        let busy = admit(&registry, &elsewhere, None).err().unwrap();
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
    fn a_released_lease_stays_released_while_a_spawned_child_still_holds_its_lock() {
        let root = tempdir("inherited");
        let (registry, leases) = files(&root);
        let work = root.join("work");
        fs::create_dir(&work).unwrap();
        let held = admit(&registry, &work, Some("alpha")).unwrap();
        let lease = fs::read_dir(&leases)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "lease"))
            .unwrap();
        let child = File::open(&lease).unwrap();
        child.try_lock_shared().unwrap();
        drop(held);
        let restore = admit(&registry, &work, None);
        assert!(restore.is_ok(), "{:?}", restore.err());
        drop((restore, child));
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
        assert!(resolve(None, None, None).is_err());
    }

    #[test]
    fn an_unusable_directory_degrades_instead_of_failing_the_launch() {
        let root = tempdir("unwritable");
        let blocker = root.join("file");
        fs::write(&blocker, b"x").unwrap();
        let registry = Registry::Files(blocker.join("leases"));
        let work = root.join("work");
        fs::create_dir(&work).unwrap();
        let turn = admit(&registry, &work, Some("one")).unwrap();
        assert!(turn.degraded().is_some());
        let (healthy, _) = files(&root);
        assert!(admit(&healthy, &work, None).is_err());
        drop(turn);
        let _restore = admit(&healthy, &work, None).unwrap();
        assert!(admit(&registry, &work, Some("other")).is_err());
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
        assert!(turn.degraded().unwrap().contains("no home"));
        let busy = admit(&registry, &root, None).err().unwrap();
        assert_eq!(busy.runs, ["one"]);
        drop(turn);
        assert!(admit(&registry, &root, None).is_ok());
    }

    #[test]
    fn gate_contention_honors_a_stop_and_the_turn_deadline() {
        let root = tempdir("gate");
        let (registry, leases) = files(&root);
        let gate = open(&leases.join("admission")).unwrap();
        gate.lock().unwrap();
        let stop = AtomicBool::new(false);
        let wait = Wait {
            timeout: Duration::from_millis(200),
            stop: Some(&stop),
        };
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(POLL);
                stop.store(true, Ordering::SeqCst);
            });
            let error = acquire(&registry, &root, Some("turn"), None, wait)
                .err()
                .unwrap();
            assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        });
        let started = Instant::now();
        let wait = Wait {
            timeout: Duration::ZERO,
            stop: None,
        };
        let error = acquire(&registry, &root, Some("turn"), None, wait)
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(started.elapsed() < Duration::from_secs(1));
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
        let stop = AtomicBool::new(false);
        let wait = Wait {
            timeout: Duration::from_secs(30),
            stop: Some(&stop),
        };
        let started = Instant::now();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(POLL);
                stop.store(true, Ordering::SeqCst);
            });
            let error = acquire(&registry, &work, Some("t"), None, wait)
                .err()
                .unwrap();
            assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        });
        assert!(started.elapsed() < Duration::from_secs(5));
        let wait = Wait {
            timeout: Duration::from_millis(60),
            stop: None,
        };
        let error = acquire(&registry, &work, Some("t"), None, wait)
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    }
}
