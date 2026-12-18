use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

fn invoke(provider: &str, prompt: &str, updates: &Sender<String>) -> std::io::Result<()> {
    orbist_trace::skip!("CLI messages and relay contents stay private");
    let mut child = Command::new("python3")
        .args([
            "-I",
            "-u",
            "-c",
            include_str!("../../../scripts/cloud/session.py"),
            provider,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(prompt.as_bytes())?;
    }
    if let Some(output) = child.stdout.take() {
        for line in BufReader::new(output).lines() {
            if updates.send(line?).is_err() {
                break;
            }
        }
    }
    if !child.wait()?.success() {
        return Err(std::io::Error::other("provider bridge stopped"));
    }
    Ok(())
}

pub(crate) fn connect(provider: &'static str) -> (Sender<String>, Receiver<String>) {
    orbist_trace::event!("desktop.cloud_selected", "provider": provider);
    let (send, input) = mpsc::channel::<String>();
    let (updates, output) = mpsc::channel();
    std::thread::spawn(move || {
        loop {
            let text = match input.recv_timeout(Duration::from_secs(10)) {
                Ok(text) => text,
                Err(mpsc::RecvTimeoutError::Timeout) if provider == "Claude" => String::new(),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            if invoke(provider, &text, &updates).is_err()
                && updates
                    .send("Blocked · check Python 3 and CLI installation".into())
                    .is_err()
            {
                break;
            }
        }
    });
    (send, output)
}
