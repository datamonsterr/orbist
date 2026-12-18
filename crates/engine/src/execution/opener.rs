use std::{
    io::{self, BufRead, BufReader},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const DETACH_WINDOW: Duration = Duration::from_millis(250);
const POLL_STEP: Duration = Duration::from_millis(10);
const TRACE_DRAIN_WAIT: Duration = Duration::from_millis(100);
const TRACE_LINE_LIMIT: usize = 64;
const TRACE_BYTE_LIMIT: usize = 8192;

fn program_label(command: &Command) -> String {
    orbist_trace::skip!("Extracts the executable file name for debug trace labels");
    Path::new(command.get_program())
        .file_name()
        .unwrap_or_else(|| command.get_program())
        .to_string_lossy()
        .into_owned()
}

fn configure_detached(command: &mut Command) {
    orbist_trace::skip!("Applies platform detachment flags before spawning an opener");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
}

fn attach_stdio(command: &mut Command, capture: bool) -> io::Result<Option<io::PipeReader>> {
    orbist_trace::skip!("Attaches null stdio by default or a bounded pipe for debug traces");
    command.stdin(Stdio::null());
    if !capture {
        command.stdout(Stdio::null()).stderr(Stdio::null());
        return Ok(None);
    }
    let (reader, writer) = io::pipe()?;
    command.stdout(writer.try_clone()?).stderr(writer);
    Ok(Some(reader))
}

fn drain_trace(reader: io::PipeReader, program: &str) {
    orbist_trace::skip!("Streams captured opener lines into browser.opener_output trace events");
    let mut bytes = 0usize;
    for line in BufReader::new(reader)
        .lines()
        .map_while(Result::ok)
        .take(TRACE_LINE_LIMIT)
    {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        bytes += line.len();
        if bytes > TRACE_BYTE_LIMIT {
            break;
        }
        orbist_trace::event!("browser.opener_output", "program": program, "line": line);
    }
}

fn relay_trace(reader: io::PipeReader, program: String) -> Option<mpsc::Receiver<()>> {
    orbist_trace::skip!("Spawns a background reader to forward opener output into the trace");
    let (done_tx, done_rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("orbist-opener-trace".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            drain_trace(reader, &program);
            let _sent = done_tx.send(());
        })
        .ok()
        .map(|_| done_rx)
}

fn reap_in_background(mut child: Child) -> io::Result<()> {
    orbist_trace::skip!("Reaps a detached opener child without blocking the caller");
    thread::Builder::new()
        .name("orbist-opener-wait".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            drop(child.wait());
        })
        .map(|_| ())
}

fn wait_detached(mut child: Child) -> io::Result<Option<ExitStatus>> {
    orbist_trace::skip!("Observes a detached opener briefly so missing handlers fall back");
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Err(error) => {
                drop(reap_in_background(child));
                return Err(error);
            }
            Ok(None) => {
                let remaining = DETACH_WINDOW.saturating_sub(start.elapsed());
                if remaining.is_zero() {
                    reap_in_background(child)?;
                    return Ok(None);
                }
                thread::sleep(remaining.min(POLL_STEP));
            }
        }
    }
}

fn spawn_detached_command(
    mut command: Command,
    trace_output: bool,
) -> io::Result<Option<ExitStatus>> {
    orbist_trace::skip!("Spawns a detached opener command; open_url records the result");
    configure_detached(&mut command);
    let program = program_label(&command);
    let reader = attach_stdio(&mut command, trace_output)?;
    let child = command.spawn()?;
    drop(command);
    let drained = reader.and_then(|reader| relay_trace(reader, program));
    let status = wait_detached(child)?;
    if status.is_some()
        && let Some(drained) = drained
    {
        let _drained = drained.recv_timeout(TRACE_DRAIN_WAIT);
    }
    Ok(status)
}

fn open_commands(commands: Vec<Command>, trace_output: bool) -> io::Result<()> {
    orbist_trace::skip!("Tries each platform opener in order; open_url records the result");
    let mut first_failure = None;
    let mut last_error = None;
    for command in commands {
        match spawn_detached_command(command, trace_output) {
            Ok(None) => return Ok(()),
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                let error = io::Error::other(format!("opener exited with status {status}"));
                if cfg!(any(target_os = "macos", windows)) {
                    return Err(error);
                }
                if first_failure.is_none() {
                    first_failure = Some(error);
                }
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(first_failure
        .or(last_error)
        .unwrap_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no URL opener worked")))
}

pub fn open_url(url: &str) -> io::Result<()> {
    let result = open_commands(open::commands(url), orbist_trace::enabled());
    orbist_trace::event!("browser.open", "opened": result.is_ok());
    result
}

pub fn open_browser(url: &str) {
    orbist_trace::skip!("open_url records the browser.open outcome");
    drop(open_url(url));
}

fn run_opener_command(mut command: Command, trace_output: bool) -> io::Result<bool> {
    orbist_trace::skip!("Runs an action opener synchronously; run_opener records the outcome");
    let program = program_label(&command);
    let reader = attach_stdio(&mut command, trace_output)?;
    let mut child = command.spawn()?;
    drop(command);
    let drained = reader.and_then(|reader| relay_trace(reader, program));
    let status = child.wait()?;
    if let Some(drained) = drained {
        let _drained = drained.recv_timeout(TRACE_DRAIN_WAIT);
    }
    Ok(status.success())
}

pub(super) fn run_opener(opener: &Path, arguments: &[&str], url: &str) -> Option<()> {
    let mut command = Command::new(opener);
    command.args(arguments).arg(url);
    let ok = run_opener_command(command, orbist_trace::enabled()).is_ok_and(|succeeded| succeeded);
    orbist_trace::event!("browser.action_open", "ok": ok);
    ok.then_some(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn detached_opener_uses_null_stdio_by_default_and_captures_in_trace() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let stdio_log = dir.path().join("stdio.txt");
        let probe = dir.path().join("xdg-open");
        let script = format!(
            concat!(
                "#!/bin/sh\n",
                "for fd in 0 1 2; do target=$(readlink /proc/$$/fd/$fd); echo \"$target\" >> \"{}\"; done\n",
                "echo 'Opening in existing browser session.'\n",
                "echo 'zygote_main_linux.cc: Broken pipe (32)' >&2\n",
            ),
            stdio_log.display()
        );
        fs::write(&probe, script)?;
        fs::set_permissions(&probe, fs::Permissions::from_mode(0o755))?;

        let mut cmd = Command::new(&probe);
        cmd.arg("https://example.invalid/auth");
        let status = spawn_detached_command(cmd, false)?;
        assert!(status.is_some_and(|exit| exit.success()));
        let recorded = fs::read_to_string(&stdio_log)?;
        let fds: Vec<_> = recorded.lines().collect();
        assert_eq!(fds, ["/dev/null", "/dev/null", "/dev/null"]);

        fs::write(&stdio_log, "")?;
        let mut events = orbist_trace::subscribe();
        let mut traced = Command::new(&probe);
        traced.arg("https://example.invalid/auth");
        let status = spawn_detached_command(traced, true)?;
        assert!(status.is_some_and(|exit| exit.success()));
        let recorded = fs::read_to_string(&stdio_log)?;
        let mut fds = recorded.lines();
        assert_eq!(fds.next(), Some("/dev/null"));
        assert!(fds.next().is_some_and(|target| target.starts_with("pipe:")));
        assert!(fds.next().is_some_and(|target| target.starts_with("pipe:")));

        let mut lines = Vec::new();
        while let Ok(event) = events.try_recv() {
            if event["event"] == "browser.opener_output"
                && let Some(line) = event["fields"]["line"].as_str()
            {
                lines.push(line.to_owned());
            }
        }
        assert!(
            lines
                .iter()
                .any(|line| line.contains("Opening in existing browser session.")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|line| line.contains("Broken pipe")),
            "{lines:?}"
        );
        Ok(())
    }
}
