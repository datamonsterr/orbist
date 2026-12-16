use std::{
    fs,
    io::{self, Read},
    sync::mpsc::channel,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use interprocess::os::windows::named_pipe::{PipeListenerOptions, pipe_mode::Bytes};
use orbist_protocol::LocalRequest;

use super::{SOCKET, exchange, stopped};

const SHORT: Duration = Duration::from_secs(1);
const CEILING: Duration = Duration::from_secs(5);

fn silent_server(directory: &std::path::Path) -> std::sync::mpsc::Sender<()> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!(r"\\.\pipe\orbist-test-{}-{nanos}", std::process::id());
    let listener = PipeListenerOptions::new()
        .path(name.as_str())
        .create_duplex::<Bytes>()
        .unwrap();
    fs::write(directory.join(SOCKET), &name).unwrap();
    let (release, released) = channel::<()>();
    thread::spawn(move || {
        let mut held = listener.accept().unwrap();
        let mut sink = [0; 64];
        while held.read(&mut sink).is_ok_and(|read| read > 0) {}
        released.recv().ok();
    });
    release
}

#[test]
fn a_silent_service_times_out_instead_of_hanging() {
    let directory = tempfile::tempdir().unwrap();
    let release = silent_server(directory.path());
    let started = Instant::now();
    let error = exchange(
        &directory.path().join(SOCKET),
        &LocalRequest::Shutdown,
        SHORT,
    )
    .err()
    .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() < CEILING);
    release.send(()).ok();
}

#[test]
fn stop_returns_in_bounded_time_against_a_silent_service() {
    let directory = tempfile::tempdir().unwrap();
    let release = silent_server(directory.path());
    let started = Instant::now();
    stopped(&directory.path().join(SOCKET), SHORT);
    assert!(started.elapsed() < Duration::from_secs(20));
    release.send(()).ok();
}

#[test]
fn a_service_that_never_reads_times_out_without_parking_the_pipe() {
    let directory = tempfile::tempdir().unwrap();
    let name = format!(r"\\.\pipe\orbist-test-idle-{}", std::process::id());
    let listener = PipeListenerOptions::new()
        .path(name.as_str())
        .create_duplex::<Bytes>()
        .unwrap();
    fs::write(directory.path().join(SOCKET), &name).unwrap();
    let (release, released) = channel::<()>();
    thread::spawn(move || {
        let held = listener.accept().unwrap();
        released.recv().ok();
        drop(held);
    });
    let started = Instant::now();
    let error = exchange(
        &directory.path().join(SOCKET),
        &LocalRequest::Shutdown,
        SHORT,
    )
    .err()
    .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() < CEILING);
    release.send(()).ok();
}
