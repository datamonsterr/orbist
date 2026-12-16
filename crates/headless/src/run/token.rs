use std::{
    env, fs,
    io::{self, BufRead, IsTerminal, Write},
    path::Path,
};

use crate::args::{NodeArgs, NodeKind};

const ARGV_WARNING: &str = "warning: --join TOKEN is visible to other local users and in shell history; use --join-file PATH, --join - (stdin) or ORBIST_JOIN instead";

pub(super) fn resolve(
    join: Option<String>,
    file: Option<&Path>,
    name: Option<&str>,
) -> io::Result<String> {
    orbist_trace::skip!("The pairing token and its source are secrets and are never traced");
    let token = match (join, file) {
        (Some(flag), _) if flag == "-" => from_stdin(name)?,
        (Some(flag), _) => {
            eprintln!("{ARGV_WARNING}");
            flag
        }
        (None, Some(path)) => from_file(path)?,
        (None, None) => env::var("ORBIST_JOIN").map_err(|_| {
            io::Error::other(
                "no pairing token: pass --join-file PATH, --join - (read from stdin) or set ORBIST_JOIN",
            )
        })?,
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
    stdin.lock().read_line(&mut line)?;
    Ok(line)
}

fn from_file(path: &Path) -> io::Result<String> {
    orbist_trace::skip!("Reading the token file must not trace its path contents");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)
            .map_err(|error| unreadable(path, &error))?
            .permissions()
            .mode();
        if mode & 0o044 != 0 {
            let shown = path.display();
            return Err(io::Error::other(format!(
                "refusing --join-file {shown}: it is readable by group or others; run chmod 600 {shown}"
            )));
        }
    }
    fs::read_to_string(path).map_err(|error| unreadable(path, &error))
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
