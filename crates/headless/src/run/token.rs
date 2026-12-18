use std::{
    fs::File,
    io::{self, BufRead, IsTerminal, Read, Write},
    path::Path,
};

use crate::args::{NodeArgs, NodeKind};

const ARGV_WARNING: &str = "warning: --join TOKEN is visible to other local users and in shell history; use --join-file PATH or --join - (stdin) instead";
const MAX_TOKEN_BYTES: u64 = 4096;

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    NotRegular,
    Shared,
    NotOwner,
}

pub(super) fn resolve(
    join: Option<String>,
    file: Option<&Path>,
    name: Option<&str>,
) -> io::Result<String> {
    orbist_trace::skip!("The pairing token and its source are secrets and are never traced");
    let token = match (join, file) {
        (Some(flag), _) if flag == "-" => from_stdin(name)?,
        (Some(flag), _) if flag.starts_with("L.") => flag,
        (Some(flag), _) => {
            orbist_trace::err!("{ARGV_WARNING}");
            flag
        }
        (None, Some(path)) => from_file(path)?,
        (None, None) => {
            return Err(io::Error::other(
                "no pairing token: pass --join-file PATH or --join - (read from stdin)",
            ));
        }
    };
    let token = token.trim().to_owned();
    if token.is_empty() {
        return Err(io::Error::other("the pairing token is empty"));
    }
    Ok(token)
}

fn from_stdin(name: Option<&str>) -> io::Result<String> {
    orbist_trace::skip!("Reading the token from stdin must not trace its value");
    let stdin = io::stdin();
    if stdin.is_terminal() {
        let mut err = io::stderr();
        write!(
            err,
            "paste the pairing token for {} and press Enter: ",
            name.unwrap_or("this worker")
        )?;
        err.flush()?;
    }
    let mut line = String::new();
    stdin
        .lock()
        .take(MAX_TOKEN_BYTES + 1)
        .read_line(&mut line)?;
    if line.len() as u64 > MAX_TOKEN_BYTES {
        return Err(io::Error::other(
            "refusing the stdin token: longer than 4096 bytes",
        ));
    }
    if line.trim().is_empty() {
        return Err(io::Error::other("no pairing token on stdin"));
    }
    Ok(line)
}

#[cfg(unix)]
fn refusal(mode: u32, owner: u32, me: u32, is_file: bool) -> Option<Refusal> {
    orbist_trace::skip!("Pure decision over file mode and owner ids");
    if !is_file {
        Some(Refusal::NotRegular)
    } else if mode & 0o077 != 0 {
        Some(Refusal::Shared)
    } else if owner != me {
        Some(Refusal::NotOwner)
    } else {
        None
    }
}

fn open_token_file(path: &Path) -> io::Result<File> {
    orbist_trace::skip!("Opens the token file without blocking on a FIFO and traces no contents");
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
            .open(path)
    }
    #[cfg(not(unix))]
    {
        File::open(path)
    }
}

fn from_file(path: &Path) -> io::Result<String> {
    orbist_trace::skip!("Reading the token file must not trace its path contents");
    let shown = path.display();
    let file = open_token_file(path).map_err(|error| unreadable(path, &error))?;
    let meta = file.metadata().map_err(|error| unreadable(path, &error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let me = rustix::process::getuid().as_raw();
        match refusal(meta.mode(), meta.uid(), me, meta.is_file()) {
            Some(Refusal::NotRegular) => {
                return Err(io::Error::other(format!(
                    "refusing --join-file {shown}: not a regular file"
                )));
            }
            Some(Refusal::Shared) => {
                return Err(io::Error::other(format!(
                    "refusing --join-file {shown}: it is accessible by group or others; run chmod 600 {shown}"
                )));
            }
            Some(Refusal::NotOwner) => {
                return Err(io::Error::other(format!(
                    "refusing --join-file {shown}: it is not owned by the current user"
                )));
            }
            None => {}
        }
    }
    #[cfg(not(unix))]
    if !meta.is_file() {
        return Err(io::Error::other(format!(
            "refusing --join-file {shown}: not a regular file"
        )));
    }
    let mut bytes = Vec::new();
    file.take(MAX_TOKEN_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| unreadable(path, &error))?;
    if bytes.len() as u64 > MAX_TOKEN_BYTES {
        return Err(io::Error::other(format!(
            "refusing --join-file {shown}: larger than 4096 bytes"
        )));
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        io::Error::other(format!("cannot read --join-file {shown}: not valid UTF-8"))
    })?;
    if text.trim().is_empty() {
        return Err(io::Error::other(format!(
            "--join-file {shown} contains no pairing token"
        )));
    }
    Ok(text)
}

fn unreadable(path: &Path, error: &io::Error) -> io::Error {
    orbist_trace::skip!("Formats a path and an OS error without touching token contents");
    io::Error::other(format!(
        "cannot read --join-file {}: {error}",
        path.display()
    ))
}

pub(super) fn flags(node: &NodeArgs) -> String {
    orbist_trace::skip!("This only formats public flag names from the coordinator's own node");
    match node.kind {
        NodeKind::System => String::new(),
        NodeKind::Embedded => " --node embedded".to_owned(),
        NodeKind::Lan => " --node lan".to_owned(),
        NodeKind::Loopback => format!(
            " --node loopback --tailnet {}",
            node.tailnet.as_deref().unwrap_or("<TAILNET>")
        ),
        NodeKind::Ssh => " --node ssh --ssh <SSH_ADDRESS> --ssh-user <SSH_USER> --ssh-key <SSH_KEY_FILE> --ssh-host-key <SSH_HOST_KEY>".to_owned(),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{Refusal, refusal};

    #[test]
    fn only_an_owned_private_regular_file_is_accepted() {
        assert_eq!(refusal(0o600, 1000, 1000, true), None);
        assert_eq!(refusal(0o400, 1000, 1000, true), None);
        assert_eq!(refusal(0o620, 1000, 1000, true), Some(Refusal::Shared));
        assert_eq!(refusal(0o604, 1000, 1000, true), Some(Refusal::Shared));
        assert_eq!(refusal(0o600, 1001, 1000, true), Some(Refusal::NotOwner));
        assert_eq!(refusal(0o600, 1000, 1000, false), Some(Refusal::NotRegular));
    }
}
