use std::{fmt::Write as _, fs, io, path::Path};

use interprocess::os::windows::{
    named_pipe::{
        PipeListenerOptions,
        pipe_mode::Bytes,
        tokio::{DuplexPipeStream, PipeListener},
    },
    security_descriptor::SecurityDescriptor,
};
use widestring::U16CString;

const NAME_FILE: &str = "local.pipe";
const OWNER_ONLY: &str = "D:P(A;;GA;;;OW)";

pub(super) async fn connect(directory: &Path) -> io::Result<DuplexPipeStream<Bytes>> {
    let name = fs::read_to_string(directory.join(NAME_FILE))?;
    DuplexPipeStream::<Bytes>::connect_by_path(name.as_str()).await
}

pub(super) struct Listener {
    listener: PipeListener<Bytes, Bytes>,
}

impl Listener {
    pub(super) fn bind(directory: &Path) -> io::Result<Self> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let mut name = r"\\.\pipe\orbist-".to_owned();
        for byte in random {
            write!(name, "{byte:02x}").map_err(io::Error::other)?;
        }
        let descriptor = U16CString::from_str(OWNER_ONLY).map_err(io::Error::other)?;
        let listener = PipeListenerOptions::new()
            .path(name.as_str())
            .security_descriptor(Some(SecurityDescriptor::deserialize(&descriptor)?))
            .create_tokio_duplex::<Bytes>()?;
        fs::write(directory.join(NAME_FILE), name)?;
        Ok(Self { listener })
    }

    pub(super) async fn accept(&self) -> io::Result<DuplexPipeStream<Bytes>> {
        self.listener.accept().await
    }
}
