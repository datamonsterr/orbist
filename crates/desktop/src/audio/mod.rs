pub(crate) mod capture;
pub mod local;

use crate::flows::Download;
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};

const MODEL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin";
const SIZE: u64 = 77_691_713;
const HASH: [u8; 32] = [
    0xbe, 0x07, 0xe0, 0x48, 0xe1, 0xe5, 0x99, 0xad, 0x46, 0x34, 0x1c, 0x8d, 0x2a, 0x13, 0x56, 0x45,
    0x09, 0x7a, 0x53, 0x82, 0x21, 0x67, 0x8b, 0x7a, 0xcd, 0xd1, 0xb1, 0x91, 0x9c, 0x6e, 0x1b, 0x21,
];

fn transfer(
    mut input: impl Read,
    mut output: impl Write,
    size: u64,
    mut progress: impl FnMut(u8),
) -> io::Result<[u8; 32]> {
    orbist_trace::skip!("The download worker reports verification and disk errors");
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 32 * 1024];
    let mut received = 0;
    let mut last = 0;
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        received += n as u64;
        if received > size {
            return Err(io::Error::other("Voice model too large"));
        }
        output.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
        let percent = u8::try_from(received * 100 / size).unwrap_or(99).min(99);
        if percent != last {
            progress(percent);
            last = percent;
        }
    }
    output.flush()?;
    Ok(hash.finalize().into())
}

fn install(path: &Path, progress: impl FnMut(u8)) -> anyhow::Result<()> {
    orbist_trace::skip!("No local paths or model download URLs in traces");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(std::time::Duration::from_secs(600)))
        .build()
        .into();
    let response = agent.get(MODEL).call()?;
    let mut file = tempfile::NamedTempFile::new_in(
        path.parent()
            .ok_or_else(|| io::Error::other("Missing model folder"))?,
    )?;
    let checksum = transfer(
        response.into_body().into_reader(),
        &mut file,
        SIZE,
        progress,
    )?;
    anyhow::ensure!(checksum == HASH, "Voice model checksum mismatch");
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[must_use]
pub fn download(path: std::path::PathBuf) -> Receiver<Download> {
    orbist_trace::event!("desktop.voice_download_started");
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut at = 0;
        let result = install(&path, |percent| {
            at = percent;
            let _sent = send.send(Download::Running(at));
        });
        orbist_trace::event!("desktop.voice_download_finished","ok":result.is_ok());
        let state = match result {
            Ok(()) => Download::Ready,
            Err(error) => Download::Failed {
                at,
                reason: if error
                    .downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::StorageFull)
                {
                    "Disk full"
                } else {
                    "Check network and disk space"
                }
                .to_owned(),
            },
        };
        let _sent = send.send(state);
    });
    receive
}

fn synth(volume: u8) -> Command {
    orbist_trace::skip!("Notice and music share local device gain");
    let mut cmd = Command::new("ffplay");
    cmd.args(["-nodisp", "-autoexit", "-loglevel", "error", "-volume"])
        .arg(volume.min(100).to_string())
        .args(["-f", "lavfi", "-i"])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

pub fn chime(volume: u8) {
    orbist_trace::skip!("The notice watcher filters mute before playback");
    std::thread::spawn(move || {
        let played = synth(volume)
            .arg("sine=frequency=880:duration=0.24,afade=t=out:st=0.06:d=0.18")
            .status()
            .is_ok_and(|status| status.success());
        orbist_trace::event!("desktop.notice_playback","ok":played,"volume":volume);
    });
}

#[derive(Default)]
pub(crate) struct Music {
    current: Option<(u8, usize)>,
    child: Option<Child>,
}

impl Music {
    pub fn update(&mut self, choice: Option<(u8, usize)>) {
        orbist_trace::skip!("Music follows saved volume, focus and mute on every tick");
        if self.current == choice {
            return;
        }
        self.current = choice;
        if let Some(mut child) = self.child.take() {
            let _stop = child.kill();
            let _reap = child.wait();
        }
        let Some((volume, style)) = choice else {
            return;
        };
        let sound = match style {
            1 => "aevalsrc=0.025*(sin(691.15*t)+sin(1035.53*t)),tremolo=f=0.15:d=0.6",
            2 => "anoisesrc=color=pink:amplitude=0.08",
            _ => "aevalsrc=0.025*(sin(1382.3*t)+sin(2071.06*t)),tremolo=f=0.2:d=0.6",
        };
        self.child = synth(volume).arg(sound).spawn().ok();
    }
}

impl Drop for Music {
    fn drop(&mut self) {
        orbist_trace::skip!("Release music device when window closes");
        self.update(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_disk_preserves_progress_and_retry_checks_content() -> io::Result<()> {
        let data = vec![7; 65536];
        let mut disk = vec![0; 32768];
        let mut at = 0;
        assert!(transfer(&data[..], &mut disk[..], 65536, |p| at = p).is_err());
        assert_eq!(at, 50);
        let mut retry = Vec::new();
        assert_eq!(
            transfer(&data[..], &mut retry, 65536, |p| at = p)?,
            <[u8; 32]>::from(Sha256::digest(&data))
        );
        assert_eq!(retry, data);
        Ok(())
    }
}
