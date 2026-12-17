use std::{
    io::Write,
    process::{Child, ChildStdin, Command, Stdio},
};

pub(super) const NO_INPUT: &str =
    "Microphone unavailable. Check the input device and microphone permission.";

pub(super) struct Recording(ChildStdin);

impl Drop for Recording {
    fn drop(&mut self) {
        orbist_trace::event!("dictation.stop");
        // FFmpeg flushes the final samples on q. A closed pipe means capture already ended.
        drop(self.0.write_all(b"q\n"));
    }
}

pub(super) fn start() -> Result<(Recording, Child), &'static str> {
    orbist_trace::event!("dictation.capture");
    let (format, device) = if cfg!(target_os = "macos") {
        ("avfoundation", ":default".to_owned())
    } else if cfg!(windows) {
        (
            "dshow",
            format!(
                "audio={}",
                std::env::var("ORBIST_MICROPHONE")
                    .map_err(|_| "Set ORBIST_MICROPHONE to the Windows input device name.")?
            ),
        )
    } else {
        ("pulse", "default".to_owned())
    };
    let mut child = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-stdin",
            "-f",
            format,
            "-i",
            &device,
            "-t",
            "300",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Install FFmpeg to record dictation.")?;
    Ok((Recording(child.stdin.take().ok_or(NO_INPUT)?), child))
}

pub(super) fn wav(pcm: &[u8]) -> Result<Vec<u8>, &'static str> {
    orbist_trace::skip!("Raw microphone samples stay in memory");
    let size = u32::try_from(pcm.len()).map_err(|_| NO_INPUT)?;
    if size == 0 || size > 300 * 32000 || !size.is_multiple_of(2) {
        return Err(NO_INPUT);
    }
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend(16000_u32.to_le_bytes());
    bytes.extend(32000_u32.to_le_bytes());
    bytes.extend(b"\x02\0\x10\0data");
    bytes.extend(size.to_le_bytes());
    bytes.extend(pcm);
    Ok(bytes)
}
