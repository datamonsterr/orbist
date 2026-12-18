use super::Job;
use std::{io, path::Path, sync::mpsc::Sender};
#[cfg(unix)]
use std::{
    io::{Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use orbist_protocol::{CrewStatus, LocalView};
#[cfg(unix)]
use orbist_trace::{FRAME_LIMIT, HANDSHAKE_ACK, HANDSHAKE_MAGIC, HANDSHAKE_SENTINEL};
use serde_json::{Map, Value};

#[cfg(unix)]
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) fn snapshot(view: &LocalView) {
    orbist_trace::event!("desktop.snapshot", "conversation": view.selected.conversation().0,
        "machines": view.machines.len(), "runs": view.runs.len(), "approvals": view.approvals.len());
    for run in &view.runs {
        if !matches!(run.status, CrewStatus::Landed | CrewStatus::Failed) {
            orbist_trace::event!("run.attached", "task": run.task, "state": run.status,
                "provider": run.provider, "account": run.account, "tools": run.tools);
        }
    }
    if let Some(cloud) = &view.cloud {
        for host in &cloud.health {
            orbist_trace::event!("machine.snapshot", "device": host.device.get(), "stale": host.stale,
                "free_mib": host.free_memory, "power": host.power,
                "agent_slots": host.agent_slots, "build_slots": host.build_slots);
        }
    }
}

#[cfg(unix)]
pub(super) struct Subscription {
    stop: Arc<AtomicBool>,
    stream: UnixStream,
    reader: Option<JoinHandle<()>>,
}

#[cfg(windows)]
pub(super) struct Subscription;

#[cfg(unix)]
impl Drop for Subscription {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        drop(self.stream.shutdown(Shutdown::Both));
        if let Some(reader) = self.reader.take() {
            drop(reader.join());
            orbist_trace::event!("trace.link.detached");
        }
    }
}

#[cfg(unix)]
fn handshake(socket: &Path) -> io::Result<UnixStream> {
    orbist_trace::skip!("attach records the result without exposing the local socket path");
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.write_all(&HANDSHAKE_SENTINEL.to_be_bytes())?;
    stream.write_all(HANDSHAKE_MAGIC)?;
    let mut ack = [0u8; HANDSHAKE_ACK.len()];
    stream.read_exact(&mut ack)?;
    if ack != *HANDSHAKE_ACK {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid_ack"));
    }
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    Ok(stream)
}

#[cfg(unix)]
pub(super) fn attach(socket: &Path, jobs: Sender<Job>, id: u64) -> Option<Subscription> {
    if !orbist_trace::enabled() {
        return None;
    }
    match connect(socket, jobs, id) {
        Ok(link) => {
            orbist_trace::event!("trace.link.attached");
            Some(link)
        }
        Err(error) => {
            orbist_trace::event!("trace.link.unsupported", "reason": error.to_string());
            None
        }
    }
}

#[cfg(windows)]
pub(super) fn attach(_socket: &Path, _jobs: Sender<Job>, _id: u64) -> Option<Subscription> {
    if !orbist_trace::enabled() {
        return None;
    }
    orbist_trace::event!("trace.link.unsupported", "reason": "windows");
    None
}

#[cfg(unix)]
fn connect(socket: &Path, jobs: Sender<Job>, id: u64) -> io::Result<Subscription> {
    orbist_trace::skip!("attach reports the outcome after the reader starts");
    let stream = handshake(socket)?;
    let control = stream.try_clone()?;
    let stop = Arc::new(AtomicBool::new(false));
    let reader_stop = Arc::clone(&stop);
    let reader = thread::Builder::new()
        .name("orbist-trace-link".to_owned())
        .spawn(move || read_loop(stream, &reader_stop, &jobs, id))?;
    Ok(Subscription {
        stop,
        stream: control,
        reader: Some(reader),
    })
}

#[cfg(unix)]
fn read_frame(stream: &mut UnixStream) -> io::Result<Vec<u8>> {
    orbist_trace::skip!("read_loop reports invalid frames and disconnects without the payload");
    let mut header = [0u8; 4];
    stream.read_exact(&mut header)?;
    let length = usize::try_from(u32::from_be_bytes(header)).map_err(io::Error::other)?;
    if length > FRAME_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame_too_large",
        ));
    }
    let mut payload = vec![0u8; length];
    stream.read_exact(&mut payload)?;
    Ok(payload)
}

#[cfg_attr(not(unix), allow(dead_code))]
fn forward(payload: &[u8]) -> io::Result<bool> {
    orbist_trace::skip!("Re-records the service event without duplicating it");
    let Value::Object(mut frame) = serde_json::from_slice(payload)? else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid_frame"));
    };
    if frame.get("pid").and_then(Value::as_u64) == Some(u64::from(std::process::id())) {
        return Ok(false);
    }
    let Some(Value::String(event)) = frame.remove("event") else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid_frame"));
    };
    let mut fields = match frame.remove("fields") {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    fields
        .entry("source".to_owned())
        .or_insert_with(|| Value::String("coordinator".to_owned()));
    if let Some(pid) = frame.remove("pid") {
        fields.insert("coordinator_pid".to_owned(), pid);
    }
    if let Some(ts_ms) = frame.remove("ts_ms") {
        fields.insert("coordinator_ts_ms".to_owned(), ts_ms);
    }
    orbist_trace::record(&event, Value::Object(fields));
    Ok(event == "trace.off")
}

#[cfg(unix)]
fn read_loop(mut stream: UnixStream, stop: &AtomicBool, jobs: &Sender<Job>, id: u64) {
    let reason = loop {
        if stop.load(Ordering::Acquire) {
            break "closed".to_owned();
        }
        if !orbist_trace::enabled() {
            break "disabled".to_owned();
        }
        match read_frame(&mut stream).and_then(|payload| forward(&payload)) {
            Ok(true) => {
                jobs.send(Job::TraceOff(id)).ok();
                break "trace_off".to_owned();
            }
            Ok(false) => {}
            Err(_) if stop.load(Ordering::Acquire) => break "closed".to_owned(),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break "eof".to_owned(),
            Err(error) => break error.to_string(),
        }
    };
    drop(stream.shutdown(Shutdown::Both));
    if !stop.load(Ordering::Acquire) {
        orbist_trace::event!("trace.link.disconnected", "reason": reason);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        io::{self, Read, Write},
        os::unix::net::UnixListener,
        thread,
        time::{Duration, Instant},
    };

    use serde_json::{Value, json};

    use super::{HANDSHAKE_ACK, HANDSHAKE_MAGIC, HANDSHAKE_SENTINEL, attach};
    use crate::live::link::SOCKET;

    fn next_matching<E>(
        mut poll: impl FnMut() -> Result<Value, E>,
        mut predicate: impl FnMut(&Value) -> bool,
    ) -> Option<Value> {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            match poll() {
                Ok(value) if predicate(&value) => return Some(value),
                Ok(_) => {}
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
        None
    }

    fn write_frame(stream: &mut impl Write, value: &Value) -> io::Result<()> {
        let bytes = serde_json::to_vec(value)?;
        let length = u32::try_from(bytes.len()).map_err(io::Error::other)?;
        stream.write_all(&length.to_be_bytes())?;
        stream.write_all(&bytes)
    }

    #[test]
    fn attach_forwards_ping_skips_own_pid_and_closes_on_drop()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let socket = dir.path().join(SOCKET);
        let listener = UnixListener::bind(&socket)?;
        let remote_pid = u64::from(std::process::id()) + 1;
        let server = thread::spawn(move || -> io::Result<usize> {
            let (mut stream, _) = listener.accept()?;
            let mut len = [0u8; 4];
            let mut magic = [0u8; HANDSHAKE_MAGIC.len()];
            stream.read_exact(&mut len)?;
            stream.read_exact(&mut magic)?;
            assert_eq!(u32::from_be_bytes(len), HANDSHAKE_SENTINEL);
            assert_eq!(magic, *HANDSHAKE_MAGIC);
            stream.write_all(HANDSHAKE_ACK)?;
            write_frame(
                &mut stream,
                &json!({"event": "desktop.trace.self_ping", "fields": {}, "pid": std::process::id(), "ts_ms": 1u64}),
            )?;
            write_frame(
                &mut stream,
                &json!({"event": "desktop.trace.ping", "fields": {"step": 7}, "pid": remote_pid, "ts_ms": 1_700_000_000_123u64}),
            )?;
            let mut byte = [0u8; 1];
            stream.read(&mut byte)
        });

        let mut rx = orbist_trace::subscribe();
        let subscription = attach(&socket, std::sync::mpsc::channel().0, 0)
            .ok_or("expected trace subscription")?;
        let mut saw_self = false;
        let forwarded = next_matching(
            || rx.try_recv(),
            |v| {
                if v["event"] == "desktop.trace.self_ping" {
                    saw_self = true;
                }
                v["event"] == "desktop.trace.ping"
            },
        )
        .ok_or("missing forwarded ping")?;
        assert!(!saw_self);
        assert_eq!(forwarded["fields"]["step"], 7);
        assert_eq!(forwarded["fields"]["source"], "coordinator");
        assert_eq!(forwarded["fields"]["coordinator_pid"], remote_pid);
        assert_eq!(
            forwarded["fields"]["coordinator_ts_ms"],
            1_700_000_000_123u64
        );
        drop(subscription);
        assert!(next_matching(|| rx.try_recv(), |v| v["event"] == "trace.link.detached").is_some());
        assert_eq!(server.join().map_err(|_| "server panicked")??, 0);
        Ok(())
    }

    #[test]
    fn forwards_trace_off() -> io::Result<()> {
        let mut rx = orbist_trace::subscribe();
        super::forward(br#"{"event":"trace.off","fields":{"reason":"service_not_debug"}}"#)?;
        assert!(
            next_matching(
                || rx.try_recv(),
                |v| v["event"] == "trace.off" && v["fields"]["reason"] == "service_not_debug"
            )
            .is_some()
        );
        Ok(())
    }

    #[test]
    fn unsupported_service_reports_and_returns_none() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let socket = dir.path().join(SOCKET);
        let listener = UnixListener::bind(&socket)?;
        let server = thread::spawn(move || -> io::Result<()> {
            let (mut stream, _) = listener.accept()?;
            let mut len = [0u8; 4];
            stream.read_exact(&mut len)?;
            assert_eq!(u32::from_be_bytes(len), HANDSHAKE_SENTINEL);
            Ok(())
        });
        let mut rx = orbist_trace::subscribe();
        assert!(attach(&socket, std::sync::mpsc::channel().0, 0).is_none());
        assert!(
            next_matching(|| rx.try_recv(), |v| v["event"] == "trace.link.unsupported").is_some()
        );
        server.join().map_err(|_| "server panicked")??;
        Ok(())
    }
}
