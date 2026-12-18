pub use privacy::register_secret_check;
mod privacy;

use std::{
    env,
    ffi::OsStr,
    fs::{self, DirBuilder, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
#[doc(hidden)]
pub use serde_json::{Value, json};
use tokio::sync::broadcast;

pub const HANDSHAKE_SENTINEL: u32 = u32::MAX;
pub const HANDSHAKE_MAGIC: &[u8; 16] = b"orbist-trace-v1\0";
pub const HANDSHAKE_ACK: &[u8; 16] = b"orbist-trace-ok\0";
pub const FRAME_LIMIT: usize = 256 << 10;
pub const KEEP_TRACES: usize = 20;
pub const KEEP_DAYS: u64 = 14;

static TRACE: Mutex<Option<Trace>> = Mutex::new(None);
static ENABLED: AtomicBool = AtomicBool::new(false);
static RECORDING: AtomicBool = AtomicBool::new(false);
const LIMIT: u64 = 32 * 1024 * 1024;
const RESERVED: u64 = 1024;

#[must_use]
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed) || listening()
}

#[must_use]
pub fn recording() -> bool {
    RECORDING.load(Ordering::Relaxed)
}

#[macro_export]
macro_rules! event {
    ($name:expr $(, $($fields:tt)*)?) => {{
        if $crate::enabled() {
            $crate::record($name, $crate::json!({
                "site": concat!(file!(), ":", line!()),
                "thread": format!("{:?}", std::thread::current().id()),
                $($($fields)*)?
            }));
        }
    }};
}

#[macro_export]
macro_rules! skip {
    ($reason:literal $(,)?) => {{
        const _: () = assert!(!$reason.trim_ascii().is_empty(), "explain the trace skip");
    }};
}

#[macro_export]
macro_rules! out {
    ($($text:tt)*) => {{
        use ::std::io::Write as _;
        drop(::std::writeln!(::std::io::stdout(), $($text)*));
    }};
}

#[macro_export]
macro_rules! err {
    ($($text:tt)*) => {{
        use ::std::io::Write as _;
        drop(::std::writeln!(::std::io::stderr(), $($text)*));
    }};
}

static EVENTS: OnceLock<broadcast::Sender<Value>> = OnceLock::new();

pub fn subscribe() -> broadcast::Receiver<Value> {
    EVENTS
        .get_or_init(|| broadcast::Sender::new(128))
        .subscribe()
}

fn listening() -> bool {
    EVENTS.get().is_some_and(|tx| tx.receiver_count() > 0)
}

fn timestamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

pub fn record(event: &str, mut fields: Value) {
    if !enabled() {
        return;
    }
    let event = privacy::text(event);
    privacy::scrub(&mut fields);
    if ENABLED.load(Ordering::Relaxed) {
        let mut slot = TRACE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(trace) = slot.as_mut()
            && ENABLED.load(Ordering::Relaxed)
            && let Err(error) = trace.record(event, &fields)
        {
            ENABLED.store(false, Ordering::Relaxed);
            trace.failed = true;
            drop(writeln!(io::stderr(), "Orbist trace stopped: {error}"));
        }
    }
    if let Some(tx) = EVENTS.get()
        && tx.receiver_count() > 0
    {
        drop(tx.send(
            json!({"event":event,"fields":fields,"pid":std::process::id(),"ts_ms":timestamp()}),
        ));
    }
}

#[must_use = "keep the guard alive for the duration of tracing"]
pub struct Guard {
    _private: (),
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut slot = TRACE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ENABLED.store(false, Ordering::Relaxed);
        RECORDING.store(false, Ordering::Relaxed);
        if let Some(mut trace) = slot.take()
            && !trace.failed
        {
            drop(
                trace
                    .record(
                        "process.exit",
                        &json!({"panicking": std::thread::panicking()}),
                    )
                    .and_then(|()| trace.file.sync_data()),
            );
        }
    }
}

#[must_use]
pub fn default_directory(home: &Path) -> PathBuf {
    home.join(".orbist/traces")
}

pub fn start(mode: &'static str) -> io::Result<Guard> {
    let dir = if let Some(dir) = env::var_os("ORBIST_TRACE_DIR").filter(|s| !s.is_empty()) {
        PathBuf::from(dir)
    } else {
        default_directory(
            &env::home_dir().ok_or_else(|| io::Error::other("missing home directory"))?,
        )
    };
    open(mode, &dir)
}

fn trace_panics() {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if ENABLED.load(Ordering::Relaxed)
                && let Ok(mut slot) = TRACE.try_lock()
                && let Some(trace) = slot.as_mut()
            {
                let fields = json!({
                    "site": info.location().map(ToString::to_string),
                    "thread": format!("{:?}", std::thread::current().id()),
                });
                drop(trace.record("process.panic", &fields));
            }
            previous(info);
        }));
    });
}

fn prepare_dir(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(io::Error::other("trace directory is a symlink"));
            }
            if !meta.file_type().is_dir() {
                return Err(io::Error::other(format!(
                    "trace path {} is not a directory",
                    dir.display()
                )));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut dirs = DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                dirs.mode(0o700);
            }
            dirs.recursive(true).create(dir)?;
        }
        Err(error) => return Err(error),
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::symlink_metadata(dir)?;
        if meta.file_type().is_symlink() {
            return Err(io::Error::other("trace directory is a symlink"));
        }
        if !meta.file_type().is_dir() {
            return Err(io::Error::other(format!(
                "trace path {} is not a directory",
                dir.display()
            )));
        }
        if meta.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!(
                        "cannot tighten trace directory permissions for {}: {error}",
                        dir.display()
                    ),
                )
            })?;
        }
    }
    Ok(())
}

fn is_trace_name(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let Some(stem) = name.strip_suffix(".jsonl") else {
        return false;
    };
    stem.len() == 32 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn prune(dir: &Path, current: &OsStr) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let cutoff = SystemTime::now().checked_sub(Duration::from_secs(KEEP_DAYS * 24 * 60 * 60));
    let mut kept = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == current || !is_trace_name(&name) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if cutoff.is_some_and(|limit| modified < limit) {
            drop(fs::remove_file(&path));
            continue;
        }
        kept.push((modified, path));
    }
    let keep_others = KEEP_TRACES.saturating_sub(1);
    if kept.len() > keep_others {
        kept.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        for (_, path) in kept.into_iter().skip(keep_others) {
            drop(fs::remove_file(path));
        }
    }
}

fn open(mode: &'static str, dir: &Path) -> io::Result<Guard> {
    let mut slot = TRACE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if slot.is_some() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    let id = base16ct::lower::encode_string(&bytes);
    let file_name = format!("{id}.jsonl");
    let path = dir.join(&file_name);
    prepare_dir(dir)?;
    let mut options = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.write(true).create_new(true).open(&path)?;
    prune(dir, OsStr::new(&file_name));
    let mut trace = Trace {
        id,
        file,
        started: Instant::now(),
        seq: 0,
        remaining: LIMIT,
        failed: false,
    };
    trace.record(
        "process.start",
        &json!({
            "mode": privacy::text(mode), "pid": std::process::id(),
            "os": env::consts::OS, "arch": env::consts::ARCH,
            "version": env!("CARGO_PKG_VERSION"),
            "parallelism": std::thread::available_parallelism().ok(),
        }),
    )?;
    drop(writeln!(
        io::stderr(),
        "Orbist trace {} at {} may contain sensitive data",
        trace.id,
        path.display()
    ));
    trace_panics();
    *slot = Some(trace);
    ENABLED.store(true, Ordering::Relaxed);
    RECORDING.store(true, Ordering::Relaxed);
    Ok(Guard { _private: () })
}

struct Trace {
    id: String,
    file: File,
    started: Instant,
    seq: u64,
    remaining: u64,
    failed: bool,
}

#[derive(Serialize)]
struct Record<'a> {
    trace_id: &'a str,
    seq: u64,
    ts_ms: u128,
    elapsed_ms: u128,
    event: &'a str,
    fields: &'a Value,
}

impl Trace {
    fn record(&mut self, event: &str, fields: &Value) -> io::Result<()> {
        let mut line = serde_json::to_vec(&Record {
            trace_id: &self.id,
            seq: self.seq + 1,
            ts_ms: timestamp(),
            elapsed_ms: self.started.elapsed().as_millis(),
            event,
            fields,
        })?;
        line.push(b'\n');
        if ENABLED.load(Ordering::Relaxed) && line.len() as u64 + RESERVED > self.remaining {
            ENABLED.store(false, Ordering::Relaxed);
            return self.record(
                "trace.loss",
                &json!({"reason":"size_limit","limit_bytes":LIMIT}),
            );
        }
        self.file.write_all(&line)?;
        self.remaining -= line.len() as u64;
        self.seq += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn disk_limit() -> Result<(), Box<dyn std::error::Error>> {
        let _lock = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir()?;
        assert!(!recording());
        let guard = open("test", dir.path())?;
        assert!(recording());
        let path = dir
            .path()
            .read_dir()?
            .next()
            .ok_or("missing trace")??
            .path();
        let before = path.metadata()?.len();
        TRACE
            .lock()
            .map_err(|_| "trace poisoned")?
            .as_mut()
            .ok_or("missing writer")?
            .remaining = RESERVED;
        let mut receiver = subscribe();
        event!("overflow");
        assert_eq!(receiver.try_recv()?["event"], "overflow");
        drop(receiver);
        assert!(!enabled());
        assert!(recording());
        event!("skipped");
        drop(guard);
        assert!(!recording());
        assert!(path.metadata()?.len() <= before + RESERVED);
        let data = std::fs::read_to_string(path)?;
        let events = data
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<Vec<Value>, _>>()?;
        assert_eq!(events.len(), 3);
        assert_eq!(events[1]["event"], "trace.loss");
        assert_eq!(events[2]["event"], "process.exit");
        Ok(())
    }

    #[test]
    fn retention_prunes_old_and_excess_traces() -> Result<(), Box<dyn std::error::Error>> {
        let _lock = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir()?;
        let now = SystemTime::now();

        let mut staggered = Vec::new();
        for i in 0..25usize {
            let name = format!("{i:032x}.jsonl");
            let path = dir.path().join(&name);
            let file = File::create(&path)?;
            let mtime = now
                .checked_sub(Duration::from_secs(u64::try_from(i + 1)? * 60))
                .ok_or("time underflow")?;
            file.set_modified(mtime)?;
            staggered.push(path);
        }

        let old_path = dir.path().join("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jsonl");
        let old_file = File::create(&old_path)?;
        let old_time = now
            .checked_sub(Duration::from_secs((KEEP_DAYS + 1) * 24 * 60 * 60))
            .ok_or("time underflow")?;
        old_file.set_modified(old_time)?;

        let keep_other = dir.path().join("notes.txt");
        File::create(&keep_other)?;
        let keep_uppercase = dir.path().join("BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB.jsonl");
        File::create(&keep_uppercase)?;

        #[cfg(unix)]
        let keep_symlink = {
            let target = dir.path().join("target.txt");
            File::create(&target)?;
            let link = dir.path().join("cccccccccccccccccccccccccccccccc.jsonl");
            std::os::unix::fs::symlink(&target, &link)?;
            link
        };

        let guard = open("test", dir.path())?;
        drop(guard);

        assert!(!old_path.exists());
        assert!(keep_other.exists());
        assert!(keep_uppercase.exists());
        #[cfg(unix)]
        assert!(fs::symlink_metadata(&keep_symlink).is_ok());

        for (i, path) in staggered.iter().enumerate() {
            if i < KEEP_TRACES - 1 {
                assert!(path.exists(), "expected recent trace {i} to survive");
            } else {
                assert!(!path.exists(), "expected excess trace {i} to be pruned");
            }
        }

        let trace_files = fs::read_dir(dir.path())?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|entry| {
                is_trace_name(&entry.file_name())
                    && fs::symlink_metadata(entry.path())
                        .is_ok_and(|meta| meta.file_type().is_file())
            })
            .count();
        assert_eq!(trace_files, KEEP_TRACES);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn existing_dir_permissions_are_tightened() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;

        let _lock = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("traces");
        fs::create_dir(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))?;
        assert_eq!(dir.metadata()?.permissions().mode() & 0o777, 0o755);

        let guard = open("test", &dir)?;
        drop(guard);

        assert_eq!(dir.metadata()?.permissions().mode() & 0o777, 0o700);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symlink_dir_is_refused_without_creating_files() -> Result<(), Box<dyn std::error::Error>> {
        let _lock = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let temp = tempfile::tempdir()?;
        let target = temp.path().join("target");
        fs::create_dir(&target)?;
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(&target, &link)?;

        let error = open("test", &link)
            .err()
            .ok_or("expected symlink directory to be refused")?;
        assert!(error.to_string().contains("symlink"));
        assert!(fs::read_dir(&target)?.next().is_none());

        let file = temp.path().join("not-a-dir");
        File::create(&file)?;
        assert!(open("test", &file).is_err());
        Ok(())
    }
}
