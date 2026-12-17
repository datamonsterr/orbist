use std::path::Path;
use std::process::{Command, Output};
use std::thread::JoinHandle;

use orbist_protocol::Capture;

use super::capture;
pub const MIC_ERROR: &str = capture::NO_INPUT;

pub trait Recording: Send {
    fn failed(&mut self) -> bool;
    fn finish(self: Box<Self>, model: &Path) -> Result<Capture, &'static str>;
}

struct Microphone {
    stop: capture::Recording,
    audio: JoinHandle<std::io::Result<Output>>,
}

pub fn start() -> Result<Box<dyn Recording>, &'static str> {
    orbist_trace::skip!("The shared microphone recorder traces device startup");
    let (stop, child) = capture::start()?;
    let audio = std::thread::spawn(move || child.wait_with_output());
    Ok(Box::new(Microphone { stop, audio }))
}

impl Recording for Microphone {
    fn failed(&mut self) -> bool {
        orbist_trace::skip!("Frequent device status poll contains no speech");
        self.audio.is_finished()
    }

    fn finish(self: Box<Self>, model: &Path) -> Result<Capture, &'static str> {
        orbist_trace::skip!("The composer handles transcript outcomes without logging speech");
        drop(self.stop);
        let output = self
            .audio
            .join()
            .map_err(|_| MIC_ERROR)?
            .map_err(|_| MIC_ERROR)?;
        if !output.status.success() {
            return Err(MIC_ERROR);
        }
        let bytes = output.stdout;
        let wave = capture::wav(&bytes)?;
        if !bytes
            .as_chunks::<2>()
            .0
            .iter()
            .any(|pair| i16::from_le_bytes(*pair).unsigned_abs() > 256)
        {
            return Ok(Capture::Silence);
        }
        let failed = || Capture::FailedTranscription {
            partial: String::new(),
        };
        let Ok(folder) = tempfile::tempdir() else {
            return Ok(failed());
        };
        let wav = folder.path().join("input.wav");
        if std::fs::write(&wav, wave).is_err() {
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
