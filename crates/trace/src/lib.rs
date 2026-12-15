mod privacy;

use std::{
    env,
    fs::{DirBuilder, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
#[doc(hidden)]
pub use serde_json::{Value, json};
use tokio::sync::broadcast;

pub const HANDSHAKE_SENTINEL: u32 = u32::MAX;
pub const HANDSHAKE_MAGIC: &[u8; 16] = b"orbist-trace-v1\0";
pub const HANDSHAKE_ACK: &[u8; 16] = b"orbist-trace-ok\0";
pub const FRAME_LIMIT: usize = 256 << 10;

static TRACE: Mutex<Option<Trace>> = Mutex::new(None);
static ENABLED: AtomicBool = AtomicBool::new(false);
const LIMIT: u64 = 32 * 1024 * 1024;
const RESERVED: u64 = 1024;

#[must_use]
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed) || listening()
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

pub fn start(mode: &'static str) -> io::Result<Guard> {
    let dir = if let Some(dir) = env::var_os("ORBIST_TRACE_DIR").filter(|s| !s.is_empty()) {
        PathBuf::from(dir)
    } else {
        env::home_dir()
            .ok_or_else(|| io::Error::other("missing home directory"))?
            .join(".orbist/traces")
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
    let path = dir.join(format!("{id}.jsonl"));
    let mut dirs = DirBuilder::new();
    let mut options = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        dirs.mode(0o700);
        options.mode(0o600);
    }
    dirs.recursive(true).create(dir)?;
    if dir.symlink_metadata()?.is_symlink() {
        return Err(io::Error::other("trace directory is a symlink"));
    }
    let file = options.write(true).create_new(true).open(&path)?;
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

#[test]
fn disk_limit() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let guard = open("test", dir.path())?;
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
    event!("skipped");
    drop(guard);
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
