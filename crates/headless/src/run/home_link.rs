use std::{io, path::Path};

use super::remote;

pub(super) fn require(state: &Path) -> io::Result<()> {
    let link = remote::joined_path(state);
    if link.is_file() {
        orbist_trace::event!("remote.home_link_found");
        return Ok(());
    }
    orbist_trace::event!("remote.home_link_missing");
    Err(io::Error::other(format!(
        "no saved home link at {}; run `orbist --headless remote-join <link> --state {}` first, or pass the --state you joined with",
        link.display(),
        state.display()
    )))
}
