use std::path::Path;
use std::process::{Child, Command, Stdio};

use orbist_protocol::Capture;

pub const MIC_ERROR: &str = "Microphone unavailable. Allow access, check SoX and retry Talk.";

pub trait Recording: Send {
    fn failed(&mut self) -> bool;
    fn finish(self: Box<Self>, model: &Path) -> Result<Capture, &'static str>;
}

pub struct Microphone {
    child: Child,
    folder: tempfile::TempDir,
}

impl Drop for Microphone {
    fn drop(&mut self) {
        orbist_trace::skip!("Always release the recording device on abandon or window close");
        let _stop = self.child.kill();
        let _reap = self.child.wait();
    }
}

const PCM: [&str; 11] = [
    "-t",
    "raw",
    "-r",
    "16000",
    "-c",
    "1",
    "-b",
    "16",
    "-e",
    "signed-integer",
    "-L",
];

pub fn start() -> Result<Box<dyn Recording>, &'static str> {
    orbist_trace::skip!("The composer records whether capture started");
    let folder = tempfile::tempdir().map_err(|_| "Cannot create recording. Check disk space.")?;
    let child = Command::new("sox")
        .args(["-q", "--buffer", "512", "-d"])
        .args(PCM)
        .arg(folder.path().join("input.raw"))
        .args(["trim", "0", "120"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| MIC_ERROR)?;
    Ok(Box::new(Microphone { child, folder }))
}

impl Recording for Microphone {
    fn failed(&mut self) -> bool {
        orbist_trace::skip!("Frequent device status poll contains no speech");
        match self.child.try_wait() {
            Ok(Some(status)) => !status.success(),
            Ok(None) => false,
            Err(_) => true,
        }
    }

    fn finish(mut self: Box<Self>, model: &Path) -> Result<Capture, &'static str> {
        orbist_trace::skip!("The composer handles transcript outcomes without logging speech");
        if self.failed() {
            return Err(MIC_ERROR);
        }
        let _stop = self.child.kill();
        self.child.wait().map_err(|_| MIC_ERROR)?;
        let raw = self.folder.path().join("input.raw");
        let wav = self.folder.path().join("input.wav");
        let bytes = std::fs::read(&raw).map_err(|_| MIC_ERROR)?;
        if !bytes
            .chunks_exact(2)
            .any(|pair| i16::from_le_bytes([pair[0], pair[1]]).unsigned_abs() > 256)
        {
            return Ok(Capture::Silence);
        }
        let failed = || Capture::FailedTranscription {
            partial: String::new(),
        };
        if !Command::new("sox")
            .args(PCM)
            .arg(raw)
            .arg(&wav)
            .output()
            .is_ok_and(|out| out.status.success())
        {
            return Ok(failed());
        }
        let Ok(output) = Command::new("whisper-cli")
            .arg("-m")
            .arg(model)
            .args(["-l", "auto", "-nt", "-sns", "-f"])
            .arg(wav)
            .output()
        else {
            return Ok(failed());
        };
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok(if !output.status.success() {
            Capture::FailedTranscription { partial: text }
        } else if text.is_empty() || text == "[BLANK_AUDIO]" {
            Capture::Silence
        } else {
            Capture::Spoken(text)
        })
    }
}
